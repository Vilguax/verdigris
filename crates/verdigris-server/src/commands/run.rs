use verdigris_protocol::commands::{Fault, ROOT, Stage, Tree};

use super::call::{Call, Outcome};
use super::realm::Realm;
use super::source::Source;
use super::table::{handler, tree};
use super::visit::Pending;

fn route(tree: &Tree, stage: &Stage) -> String {
    let root = (stage.root != ROOT).then_some(stage.root);
    let nodes = stage.nodes.iter().map(|(node, _)| *node);
    let names = root.into_iter().chain(nodes);
    let names: Vec<&str> = names.map(|node| tree.node(node).name.as_str()).collect();
    names.join(" ")
}

async fn attempt(realm: &Realm, source: &Source, input: &str) -> Outcome {
    let tree = tree();
    let mut stages = tree.read(input, source.level)?;
    let failed = || Fault::new("command.failed");
    let stage = stages.pop().ok_or_else(failed)?;
    let route = route(tree, &stage);
    let handler = handler(&route).ok_or_else(failed)?;
    let call = Call::new(realm.clone(), source.clone(), route, stage);
    handler(&call).await
}

pub(crate) fn perform<'a>(
    realm: &'a Realm,
    source: Source,
    input: &'a str,
) -> Pending<'a, Option<i32>> {
    Box::pin(async move {
        let outcome = attempt(realm, &source, input).await;
        let refused = |fault: Fault| source.refuse(&fault, input);
        outcome.map_err(refused).ok()
    })
}
