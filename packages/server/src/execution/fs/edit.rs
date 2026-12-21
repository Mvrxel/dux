//! Exact text edits, matched and shown before anything is written.
use serde::Deserialize;
use std::ops::Range;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(in crate::execution) struct Edit {
    pub old_text: String,
    pub new_text: String,
    #[serde(default)]
    pub replace_all: bool,
}

pub(super) struct Change {
    range: Range<usize>,
    text: String,
}

fn slice(text: &str, range: Range<usize>) -> &str {
    text.get(range).unwrap_or_default()
}

/// Match every edit against the original text, so earlier edits never move later ones.
pub(super) fn plan(text: &str, edits: &[Edit]) -> Result<Vec<Change>, String> {
    if edits.is_empty() {
        return Err("Supply at least one edit".into());
    }
    let breaks = text.matches('\n').count();
    let crlf = breaks > 0 && breaks == text.matches("\r\n").count();
    let native = |part: &str| {
        if crlf {
            part.replace("\r\n", "\n").replace('\n', "\r\n")
        } else {
            part.to_owned()
        }
    };
    let mut changes = Vec::new();
    for (index, edit) in edits.iter().enumerate() {
        let (old, new) = (native(&edit.old_text), native(&edit.new_text));
        if old.is_empty() || old == new {
            return Err(format!(
                "edits[{index}]: oldText must not be empty or equal to newText"
            ));
        }
        let starts: Vec<_> = text.match_indices(&old).map(|(start, _)| start).collect();
        match starts.len() {
            0 => {
                return Err(format!(
                    "edits[{index}]: oldText not found. Read the file and copy the text exactly."
                ));
            }
            1 => (),
            count if !edit.replace_all => {
                return Err(format!(
                    "edits[{index}]: oldText matches {count} places. Include more surrounding text or set replaceAll."
                ));
            }
            _ => (),
        }
        changes.extend(starts.into_iter().map(|start| Change {
            range: start..start + old.len(),
            text: new.clone(),
        }));
    }
    changes.sort_by_key(|change| change.range.start);
    if changes
        .windows(2)
        .any(|pair| matches!(pair, [a, b] if a.range.end > b.range.start))
    {
        return Err("Edits overlap. Merge them into one edit.".into());
    }
    Ok(changes)
}

/// One change that covers the lines that differ between two versions.
pub(super) fn difference(old: &str, new: &str) -> Vec<Change> {
    if old == new {
        return Vec::new();
    }
    let common = |a: &mut dyn Iterator<Item = &str>, b: &mut dyn Iterator<Item = &str>| {
        a.zip(b)
            .take_while(|(a, b)| a == b)
            .map(|(line, _)| line.len())
            .sum::<usize>()
    };
    let start = common(
        &mut old.split_inclusive('\n'),
        &mut new.split_inclusive('\n'),
    );
    let (old_rest, new_rest) = (slice(old, start..old.len()), slice(new, start..new.len()));
    let end = common(
        &mut old_rest.split_inclusive('\n').rev(),
        &mut new_rest.split_inclusive('\n').rev(),
    );
    vec![Change {
        range: start..old.len() - end,
        text: slice(new_rest, 0..new_rest.len() - end).to_owned(),
    }]
}

fn render(text: &str, range: Range<usize>, changes: &[Change]) -> String {
    let mut result = String::new();
    let mut position = range.start;
    for change in changes {
        result.push_str(slice(text, position..change.range.start));
        result.push_str(&change.text);
        position = change.range.end;
    }
    result.push_str(slice(text, position..range.end));
    result
}

pub(super) fn apply(text: &str, changes: &[Change]) -> String {
    render(text, 0..text.len(), changes)
}

/// Whole lines before and after, so an approval shows what the file will contain.
pub(super) fn describe(text: &str, changes: &[Change]) -> String {
    let line_end = |from: usize| {
        slice(text, from..text.len())
            .find('\n')
            .map_or(text.len(), |offset| from + offset + 1)
    };
    // The range of whole lines a change touches. One that ends a line stops there.
    let lines = |change: &Change| {
        let start = slice(text, 0..change.range.start)
            .rfind('\n')
            .map_or(0, |offset| offset + 1);
        let touched = slice(text, start..change.range.end);
        let complete = (touched.is_empty() || touched.ends_with('\n'))
            && (change.text.ends_with('\n')
                || (change.text.is_empty() && change.range.start == start));
        let end = if complete {
            change.range.end
        } else {
            line_end(change.range.end)
        };
        start..end
    };
    let mut output = String::new();
    let mut rest = changes;
    while let Some(first) = rest.first() {
        let mut range = lines(first);
        let mut count = 1;
        while let Some(next) = rest.get(count).map(lines)
            && next.start < range.end
        {
            range.end = range.end.max(next.end);
            count += 1;
        }
        let (group, later) = rest.split_at(count);
        rest = later;
        let number = slice(text, 0..range.start).matches('\n').count() + 1;
        output.push_str(&format!("@@ line {number}\n"));
        for (mark, body) in [
            ("- ", slice(text, range.clone()).to_owned()),
            ("+ ", render(text, range, group)),
        ] {
            for line in body.lines() {
                output.push_str(&format!("{mark}{line}\n"));
            }
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(old: &str, new: &str) -> Edit {
        Edit {
            old_text: old.into(),
            new_text: new.into(),
            replace_all: false,
        }
    }

    fn applied(text: &str, edits: &[Edit]) -> Result<String, String> {
        plan(text, edits).map(|changes| apply(text, &changes))
    }

    #[test]
    fn edits_match_the_original_and_keep_everything_else() {
        let text = "one\ntwo\nthree\n";
        assert_eq!(
            applied(text, &[edit("three", "3"), edit("one\n", "two\n")]).as_deref(),
            Ok("two\ntwo\n3\n")
        );
        let all = Edit {
            replace_all: true,
            ..edit("t", "T")
        };
        assert_eq!(applied(text, &[all]).as_deref(), Ok("one\nTwo\nThree\n"));
    }

    #[test]
    fn unclear_edits_are_refused() {
        for (edits, reason) in [
            (vec![], "at least one"),
            (vec![edit("", "x")], "empty"),
            (vec![edit("b", "b")], "equal"),
            (vec![edit("z", "x")], "not found"),
            (vec![edit("a", "x")], "2 places"),
            (vec![edit("a b", "x"), edit("b a", "y")], "overlap"),
        ] {
            let error = applied("a b a", &edits).expect_err("the edit must be refused");
            assert!(error.contains(reason), "{error}");
        }
    }

    #[test]
    fn windows_line_endings_survive() {
        assert_eq!(
            applied("a\r\nb\r\nc\r\n", &[edit("a\nb", "x\ny\nz")]).as_deref(),
            Ok("x\r\ny\r\nz\r\nc\r\n")
        );
    }

    #[test]
    fn a_description_shows_whole_lines_once() {
        let text = "let a = 1;\nlet b = 2;\nlet c = 3;\n";
        let show = |edits: &[Edit]| {
            describe(
                text,
                &plan(text, edits).expect("a valid edit must be planned"),
            )
        };
        assert_eq!(
            show(&[edit("b", "x"), edit("2", "5")]),
            "@@ line 2\n- let b = 2;\n+ let x = 5;\n"
        );
        assert_eq!(
            show(&[edit("let b = 2;\n", "")]),
            "@@ line 2\n- let b = 2;\n"
        );
        assert_eq!(
            show(&[edit(" 1;\n", "")]),
            "@@ line 1\n- let a = 1;\n- let b = 2;\n+ let a =let b = 2;\n"
        );
        assert_eq!(
            show(&[edit("1;\n", "1; ")]),
            "@@ line 1\n- let a = 1;\n- let b = 2;\n+ let a = 1; let b = 2;\n"
        );
    }

    #[test]
    fn a_replacement_shows_only_the_lines_that_differ() {
        for (old, new, shown) in [
            ("a\nb\nc\n", "a\nx\nc\n", "@@ line 2\n- b\n+ x\n"),
            ("a\nc\n", "a\nb\nc\n", "@@ line 2\n+ b\n"),
            ("a\na\n", "a\n", "@@ line 2\n- a\n"),
            ("", "a", "@@ line 1\n+ a\n"),
            ("a", "a", ""),
        ] {
            let changes = difference(old, new);
            assert_eq!(apply(old, &changes), new);
            assert_eq!(describe(old, &changes), shown);
        }
    }
}
