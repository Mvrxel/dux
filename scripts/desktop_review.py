"""Local visual review of the private evidence produced by verify-dux."""

import argparse
import os
from html import escape
from pathlib import Path
from urllib.parse import quote


def evidence(value):
    path = Path(value).resolve()
    if not (path / "actions.txt").is_file() or not any(path.glob("*.png")):
        raise argparse.ArgumentTypeError(f"Expected desktop captures and actions.txt in {path}")
    return path


def review(output, baseline=None):
    def url(path):
        return quote(os.path.relpath(path, output))

    def figure(path, label):
        links = " ".join(
            f'<a href="{url(file)}">{title}</a>'
            for file, title in [(path.with_suffix(".json"), "Tree"),
                                (path.with_suffix(".input.json"), "Input")]
            if file.is_file()
        )
        return f"""<figure><figcaption>{label} · {links}</figcaption>
<a href="{url(path)}"><img loading="lazy" alt="{escape(path.stem)}" src="{url(path)}"></a></figure>"""

    current = {p.name: p for p in output.glob("*.png")}
    previous = {p.name: p for p in baseline.glob("*.png")} if baseline else {}
    sections = []
    for name in sorted(current.keys() | previous.keys()):
        before, after = previous.get(name), current.get(name)
        status = ""
        if baseline:
            if not before:
                status = "Added"
            elif not after:
                status = "Missing"
            elif before.read_bytes() == after.read_bytes():
                status = "Identical"
            else:
                status = "Changed"
        images = "".join(figure(path, label) for path, label in
                         [(before, "Before"), (after, "Current")] if path)
        sections.append(f'<section class="{status}"><h2>{escape(Path(name).stem)} '
                        f'<small>{status}</small></h2><div>{images}</div></section>')

    compare = ""
    if baseline:
        compare = f""" · <a href="{url(baseline / 'actions.txt')}">Previous actions</a>
<p>PNG bytes can change with timestamps or temporary paths. Inspect the images and trees.</p>
<input id="changes" type="checkbox"><label for="changes"> Hide identical captures</label>"""
    page = output / "review.html"
    page.write_text(f"""<!doctype html>
<html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width">
<title>dux desktop review</title>
<style>
body {{margin:40px;font:14px/20px Inter,system-ui,sans-serif}}
h1,h2 {{font:500 20px/24px Inter,system-ui,sans-serif}}
section {{margin-top:40px}}
div {{display:flex;gap:24px;flex-wrap:wrap}}
figure {{flex:1 1 360px;margin:0;min-width:0}}
small,figcaption,p {{font:400 14px/20px Inter,system-ui,sans-serif;color:#666}}
figcaption {{margin-bottom:12px}}
img {{max-width:100%;box-sizing:border-box;border:1px solid #0002}}
a {{color:inherit}}
#changes:checked ~ .Identical {{display:none}}
</style>
<h1>dux desktop · {len(current)} captures</h1>
<a href="actions.txt">Current actions</a>{compare}
{''.join(sections)}
</html>""", encoding="utf-8")
    print(f"Review: {page.as_uri()}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=evidence)
    parser.add_argument("--compare", type=evidence)
    args = parser.parse_args()
    review(args.output, args.compare)
