mod approval;
mod catalog;
mod dispatch;

use super::{Output, Runner, message};
use crate::engine::review::Admitted;
use catalog::BUILTINS;
use dux_agent::review::clip;
use serde_json::Value;
use uuid::Uuid;

/// Bytes of a result kept for the model in case the script around it is interrupted.
const REPORTED: usize = 4 * 1024;

pub(super) fn argument<T: serde::de::DeserializeOwned>(
    args: &[Value],
    index: usize,
) -> Result<T, String> {
    serde_json::from_value(args.get(index).ok_or("Missing argument")?.clone())
        .map_err(|e| e.to_string())
}

impl Runner<'_> {
    pub(super) async fn operation(
        &mut self,
        id: Uuid,
        name: String,
        args: Vec<Value>,
        depth: u8,
        readonly: bool,
    ) -> Output {
        if !self.allowed(&name) {
            return Err("Operation unavailable in this space".into());
        }
        let builtin = BUILTINS.iter().find(|op| op.name == name);
        let (effect, args) = self.effect(&name, args, builtin, readonly).await?;
        let scope = self.scope;
        let label = approval::label(&name, &args);
        let operation = name.clone();
        let (op, mut admitted) = self
            .host
            .change(move |e| e.begin_op(scope, id, &operation, &label, effect))
            .await
            .map_err(message)?
            .0;
        if let Admitted::Check(detail) = admitted {
            let concern = self.check(&name, &args).await?;
            let operation = name.clone();
            admitted = self
                .host
                .change(move |e| e.checked(scope, op, &operation, detail, concern))
                .await
                .map_err(message)?
                .0;
        }
        if let Admitted::Ask(approval) = admitted {
            if !approval.await.map_err(|_closed| "Approval expired")? {
                return Err("Operation denied".into());
            }
            self.host
                .engine
                .call(move |e| e.active(scope))
                .await
                .map_err(message)?;
        }
        let result = self
            .invoke(id, &name, &args, depth, builtin.map(|op| op.handler))
            .await;
        self.remember(&name, &args, &result);
        let success = result.is_ok();
        let returned = match &result {
            Ok(value) => clip(&value.to_string(), REPORTED).into_owned(),
            Err(error) => clip(error, REPORTED).into_owned(),
        };
        self.host
            .engine
            .call(move |e| e.finish_op(op, success, &returned))
            .await
            .map_err(message)?;
        result
    }
}

pub(super) fn names() -> impl Iterator<Item = &'static str> {
    BUILTINS.iter().map(|op| op.name)
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_operation_is_described_in_plain_words() {
        for name in super::names() {
            assert!(dux_protocol::operation::known(name), "describe {name}");
        }
    }
}
