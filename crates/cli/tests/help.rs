use std::process::Command;

#[test]
fn help_aliases_work_before_all_subcommand_side_effects() {
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_k-dirsize"))
            .args(args)
            .output()
            .unwrap()
    };
    let general = run(&["/?"]);
    assert!(general.status.success());
    assert_eq!(general.stdout, run(&["--help"]).stdout);
    for topic in [
        "gui",
        "tui",
        "scan",
        "report",
        "profiles",
        "duplicates",
        "dedupe",
        "verify-link",
        "remember-link",
        "snapshot",
        "compare",
        "mcp",
        "sync",
        "bench",
        "verify",
        "log",
    ] {
        let args = run(&["help", topic]);
        assert!(args.status.success(), "{topic}");
        assert_eq!(args.stdout, run(&[topic, "/?"]).stdout);
        assert!(String::from_utf8(args.stdout)
            .unwrap()
            .starts_with(&format!("## {topic}\n")));
    }
    assert!(run(&[
        "dedupe",
        "verify-link",
        "remember-link",
        "missing-original",
        "missing-copy",
        "--apply",
        "-h"
    ])
    .status
    .success());
    assert!(!run(&["help", "unknown-topic"]).status.success());
}
