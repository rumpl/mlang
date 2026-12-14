use super::{Compiler, exact};
use crate::{Definition, expression::Types};
use anyhow::{Context, Result, ensure};
use heck::ToUpperCamelCase;
use mlang_core::{Kind, Language};

impl Compiler<'_> {
    /// Infer only builders declared by the operation's options binding. A
    /// method using the same input but returning a plain future is not a factory.
    pub(super) fn infer_builder(
        &self,
        owner: Option<&str>,
        method: &str,
        config: &super::options::Options,
    ) -> Result<Option<String>> {
        let Some(representation) = self.profile.awaitable.as_deref() else {
            return Ok(None);
        };
        let action = method.to_upper_camel_case();
        let key = format!("{}.{method}", owner.unwrap_or("fn"));
        let candidate = if let Some(explicit) = self.profile.builders.get(&key) {
            ensure!(
                config.owners.contains(explicit),
                "{key}: {explicit} is not an options builder"
            );
            Some(explicit.clone())
        } else {
            let short = format!("{action}Request");
            let qualified = owner.map(|name| format!("{action}{name}Request"));
            let mut matches = config
                .owners
                .iter()
                .filter(|n| **n == short || qualified.as_ref() == Some(*n));
            let first = matches.next().cloned();
            ensure!(matches.next().is_none(), "ambiguous builder for {key}");
            first
        };
        Ok(candidate.map(|builder| format!("${representation}<{{T}}, {builder}>")))
    }

    /// A Rust request representation carries both the awaited output and the
    /// builder. Generate one trait check per builder, even for shared factories.
    pub(super) fn check_awaitable(&mut self, factory: &mut Definition, loc: &str) -> Result<()> {
        let (Some(name), Some(ret)) = (&self.profile.awaitable, &factory.returns) else {
            return Ok(());
        };
        let Some(args) = Types::arguments(ret, name)? else {
            return Ok(());
        };
        ensure!(
            self.lang == Language::Rust,
            "awaitable requires a Rust profile"
        );
        let [output, builder] = args.as_slice() else {
            anyhow::bail!("expected ${name}<Output, Builder>")
        };
        let concrete = self
            .vocab
            .types
            .resolve(ret, self.lang)?
            .context("unmapped builder")?
            .concrete;
        ensure!(
            &concrete == builder,
            "${name} must return its builder argument"
        );
        factory.is_async = Some(false);
        if factory.kind == Kind::Method {
            factory.receiver = Some("&self".into());
        }
        if let Some(previous) = self.awaitables.insert(builder.clone(), output.clone()) {
            ensure!(
                previous == *output,
                "conflicting IntoFuture outputs for {builder}: {previous} and {output}"
            );
            return Ok(());
        }
        let mut rule = self.rule(&format!("{builder}.output"), Kind::Implementation, loc);
        rule.owner = Some(exact(builder));
        rule.trait_name = Some("IntoFuture".into());
        rule.associated_types
            .insert("Output".into(), self.assertion(output.clone())?);
        rule.message = format!("Implement IntoFuture for {builder} with Output = {output} ({loc})");
        self.rules.push(rule);
        Ok(())
    }
}
