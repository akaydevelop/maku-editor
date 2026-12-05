//! The agent-facing batch and inspect options of the MCP tools.

use super::*;

/// The text of a tool result as JSON.
fn result_json(r: &Value) -> Value {
    serde_json::from_str(r["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
}

fn bins(n: u32) -> Vec<Value> {
    (0..n).map(|i| json!({"id": "file.newBin", "params": {"name": format!("b{i}")}})).collect()
}

async fn tree(c: &mut Client, id: u64) -> Value {
    result_json(&c.call(id, "project_inspect", json!({})).await)["root"].clone()
}

async fn history(c: &mut Client, id: u64) -> Value {
    result_json(&c.call(id, "command_run", json!({"id": "history.list"})).await)
}

/// `command_batch`: `atomic` takes everything back on a failure and says which step failed,
/// `undoLabel` makes the whole batch one undo step, and a long batch is not cut off.
#[tokio::test(flavor = "multi_thread")]
async fn batches_roll_back_atomically_and_group_their_undo() {
    let mut c = Client::start(demo());
    c.init().await;

    let (before_tree, before_hist) = (tree(&mut c, 1).await, history(&mut c, 2).await);
    let mut steps = bins(3);
    steps.push(json!({"id": "no.such.command"}));
    steps.extend(bins(2));
    let r = c.call(3, "command_batch", json!({"steps": steps, "atomic": true})).await;
    assert_eq!(r["result"]["isError"], true, "{r}");
    let v = result_json(&r);
    assert_eq!(
        (v["rolledBack"].as_bool(), v["failedStep"]["index"].as_u64(), v["failedStep"]["id"].as_str()),
        (Some(true), Some(3), Some("no.such.command")),
        "{v}"
    );
    assert_eq!(tree(&mut c, 4).await, before_tree, "the project is as before the batch");
    assert_eq!(history(&mut c, 5).await, before_hist, "and so is the history");

    // not atomic: the steps before the failure stay
    let mut steps = bins(2);
    steps.push(json!({"id": "no.such.command"}));
    c.call(6, "command_batch", json!({"steps": steps})).await;
    assert_ne!(tree(&mut c, 7).await, before_tree);

    // one undo step with the label, however many steps (past the 100 people reported)
    let hist = history(&mut c, 8).await;
    let r = c.call(9, "command_batch", json!({"steps": bins(150), "undoLabel": "Claude zoom pass"})).await;
    assert_eq!(r["result"]["isError"], false, "{r}");
    let v = result_json(&r);
    assert_eq!((v["completed"].as_u64(), v["undoSteps"].as_u64()), (Some(150), Some(150)), "{v}");
    let after = history(&mut c, 10).await;
    assert_eq!(after["undo"].as_array().unwrap().len(), hist["undo"].as_array().unwrap().len() + 1);
    assert_eq!(after["undo"].as_array().unwrap().last().unwrap(), "Claude zoom pass");
    c.call(11, "command_run", json!({"id": "edit.undo"})).await;
    assert_eq!(history(&mut c, 12).await["undo"], hist["undo"], "one undo takes the whole batch back");
}

/// `sequence_inspect` takes the filters, and still refuses unknown arguments.
#[tokio::test(flavor = "multi_thread")]
async fn sequence_inspect_filters_over_mcp() {
    let mut c = Client::start(demo());
    c.init().await;
    let full = result_json(&c.call(1, "sequence_inspect", json!({})).await);
    let r = c.call(2, "sequence_inspect", json!({"tracks": ["V1"], "effects": false, "range": {"start": 0, "end": {"seconds": 1}}})).await;
    let v = result_json(&r);
    assert!(v["returned"].as_u64().unwrap() < v["clipCount"].as_u64().unwrap(), "{v}");
    assert!(v.to_string().len() < full.to_string().len());
    let r = c.call(3, "sequence_inspect", json!({"track": "V1"})).await;
    assert_eq!(r["error"]["code"], -32602, "{r}");
}
