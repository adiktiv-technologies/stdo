use std::{
    fs,
    process::{Command, Output},
};
use tempfile::tempdir;

fn invoke(dir: &std::path::Path, yaml: &str, args: &[&str]) -> Output {
    fs::write(dir.join("stdo.yaml"), yaml).unwrap();
    Command::new(env!("CARGO_BIN_EXE_stdo"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
}

#[test]
fn order_only_edges_and_locks() {
    let d = tempdir().unwrap();
    let yaml = r#"version: "1.0"
name: ordering
max_concurrency: 2
steps:
  - id: first
    cmd: [sh, -c, 'sleep 0.05; touch ready; echo unwanted']
    capture_stdout: false
  - id: second
    depends_on: [first, first]
    resource_lock: db
    cmd: [sh, -c, 'test -f ready && test -z "$(cat)" && mkdir lock && sleep 0.05 && rmdir lock']
  - id: third
    depends_on: [first]
    resource_lock: db
    cmd: [sh, -c, 'mkdir lock && sleep 0.05 && rmdir lock']
"#;
    let o = invoke(d.path(), yaml, &["run"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    for bad in ["unknown", "second"] {
        assert!(
            !invoke(d.path(), &yaml.replace("first, first", bad), &["doctor"])
                .status
                .success()
        );
    }
}

#[test]
fn missing_is_not_cached_or_confused_with_exit_127() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempdir().unwrap();
    let yaml = r#"version: '1.0'
name: probe
steps:
  - id: probe
    cmd: [./probe]
    optional: true
    cache: true
    ignore_exit_code: true
output: "{{ steps.probe.missing | lower }} {{ steps.probe.exit_code }} {{ steps.probe.stdout }}"
"#;
    let doctor = invoke(d.path(), yaml, &["doctor"]);
    assert!(doctor.status.success());
    assert_eq!(
        doctor.stdout,
        b"probe: 1 step in 1 layer, required executables available\n"
    );
    for args in [
        vec!["run", "-t"],
        vec!["run", "-t", "--no-cache"],
        vec!["top", "--once"],
    ] {
        let o = invoke(d.path(), yaml, &args);
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        if args[0] == "top" {
            assert!(String::from_utf8_lossy(&o.stderr).contains("○ MISSING"));
        }
        assert_eq!(o.stdout, b"true 127 ");
        assert!(String::from_utf8_lossy(&o.stderr)
            .to_lowercase()
            .contains("missing"));
    }
    assert!(!d.path().join(".stdo/cache").exists());
    let probe = d.path().join("probe");
    fs::write(&probe, "#!/bin/sh\nprintf found\nexit 127\n").unwrap();
    fs::set_permissions(&probe, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(invoke(d.path(), yaml, &["run"]).stdout, b"false 127 found");
}

#[test]
fn pipes_reserve_a_whole_chain() {
    let d = tempdir().unwrap();
    let yaml = r#"version: '1.0'
name: streaming
max_concurrency: 2
steps:
  - id: send
    cmd: [echo, hello]
    resource_lock: a
    capture_stdout: false
  - id: receive
    cmd: [cat]
    resource_lock: b
    pipe_from: send
output: "{{ steps.receive.stdout }}"
"#;
    assert_eq!(invoke(d.path(), yaml, &["run"]).stdout, b"hello\n");
    for bad in [
        yaml.replace("concurrency: 2", "concurrency: 1"),
        yaml.replace("lock: b", "lock: a"),
    ] {
        assert!(!invoke(d.path(), &bad, &["doctor"]).status.success());
    }
    let ordered = yaml.replace("pipe_from: send", "pipe_from: send\n    depends_on: [send]");
    assert!(!invoke(d.path(), &ordered, &["doctor"]).status.success());
    let buffered = ordered
        .replace("capture_stdout: false", "capture_stdout: true")
        .replace("concurrency: 2", "concurrency: 1");
    assert_eq!(invoke(d.path(), &buffered, &["run"]).stdout, b"hello\n");
    let missing = yaml.replace("cmd: [echo, hello]", "cmd: [./absent]\n    optional: true");
    assert!(invoke(d.path(), &missing, &["run"]).status.success());
}

#[test]
fn wide_layer_respects_limit() {
    let d = tempdir().unwrap();
    let mut yaml = "version: '1.0'\nname: wide\nmax_concurrency: 2\nsteps:\n".to_string();
    for i in 0..28 {
        yaml.push_str(&format!("  - id: task{i}\n    cmd: [sh, -c, 'slot=one; mkdir one 2>/dev/null || {{ slot=two; mkdir two || exit 1; }}; sleep 0.02; rmdir $slot']\n"));
    }
    let o = invoke(d.path(), &yaml, &["run"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(!invoke(
        d.path(),
        &yaml.replace("max_concurrency: 2", ""),
        &["doctor"]
    )
    .status
    .success());
}

#[test]
fn optional_search_skips_invalid_path_entries() {
    let d = tempdir().unwrap();
    fs::write(
        d.path().join("stdo.yaml"),
        r#"version: '1.0'
name: search
steps:
  - id: probe
    cmd: [absent-tool]
    optional: true
    cache: true
output: "{{ steps.probe.exit_code }}"
"#,
    )
    .unwrap();
    let check = |action: &str| {
        Command::new(env!("CARGO_BIN_EXE_stdo"))
            .arg(action)
            .current_dir(d.path())
            .env("PATH", "/dev/null:.")
            .output()
            .unwrap()
    };
    assert!(check("doctor").status.success());
    assert_eq!(check("run").stdout, b"127");
    fs::write(d.path().join("absent-tool"), "not executable").unwrap();
    assert!(!check("doctor").status.success());
    assert!(!check("run").status.success());
}
