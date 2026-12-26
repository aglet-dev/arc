mod common;

use std::fs;

use common::{Bench, Setup};

fn add(bench: &Bench, rest: &[&str]) -> common::Output {
    bench.arc(&[&["node", "add", "box", "box"], rest].concat())
}

#[test]
fn a_node_is_checked_and_kept() {
    let bench = Bench::without_node(Setup {
        is_bare: true,
        ..Setup::default()
    });
    bench.arc(&["node", "ls"]).ok().says("no nodes yet");
    fs::create_dir(bench.far.join("work")).unwrap();
    add(&bench, &["--workdir", "~/work", "--tag", "gpu", "--env", "TOKEN=hunter2"])
        .ok()
        .says("installed runner")
        .says("added box")
        .says("/far/work")
        .says("gpu");
    assert!(bench.runner().is_file());
    let list = bench.arc(&["node", "ls"]).ok();
    list.says("[box] box ")
        .says("workdir ~/work env TOKEN")
        .never_says("hunter2");
    add(&bench, &[]).failed(125).says("--force");
    add(&bench, &["--force"]).ok().never_says("installed");
    bench.arc(&["node", "rm", "box"]).ok();
    bench
        .arc(&["node", "rm", "box"])
        .failed(125)
        .says("no node is called 'box'");
}
