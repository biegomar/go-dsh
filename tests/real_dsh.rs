//! Opt-in smoke tests against a real DSH 0.3.0-rc.4 installation and Web UI.
//! Run with `cargo test --test real_dsh -- --ignored --nocapture`.

use std::process::Command;

use serde_json::json;

fn configured_dsh() -> String {
    let bin = std::env::var("DSHGO_TEST_DSH_BIN").expect("set DSHGO_TEST_DSH_BIN to the DSH 0.3.0-rc.4 executable");
    std::env::set_var("DSHGO_DSH_BIN", &bin);
    bin
}

fn assert_expected_version(bin: &str) {
    let expected = std::env::var("DSHGO_TEST_DSH_VERSION").unwrap_or_else(|_| "0.3.0-rc.4".into());
    let output = Command::new(bin).arg("--version").output().expect("run dsh --version");
    assert!(output.status.success(), "dsh --version failed: {}", String::from_utf8_lossy(&output.stderr));
    let actual = String::from_utf8_lossy(&output.stdout);
    assert!(actual.contains(&expected), "expected DSH {expected}, got {}", actual.trim());
}

#[test]
#[ignore = "requires DSH 0.3.0-rc.4; configure DSHGO_TEST_DSH_BIN"]
fn real_headless_dsh_accepts_profile_patch_and_config_dump() {
    let bin = configured_dsh();
    assert_expected_version(&bin);
    let patch = tempfile::NamedTempFile::new().unwrap();
    let dsh = go_dsh::dsh::dsh_command(&["--profile", "headless", "--patch", patch.path().to_str().expect("UTF-8 temp path"), "--dump-config"])
        .expect("resolve DSH command");
    let dsh_home = tempfile::tempdir().unwrap();
    let output = Command::new(dsh.cmd)
        .args(dsh.args)
        .envs(dsh.env)
        .env("DSH_HOME", dsh_home.path())
        .output()
        .expect("run DSH config dump");
    assert!(output.status.success(), "DSH rejected go-dsh's profile/patch launch arguments:\n{}", String::from_utf8_lossy(&output.stderr));
    assert!(!output.stdout.is_empty(), "DSH config dump was empty");
}

#[test]
#[ignore = "requires a disposable DSH Web server; set DSHGO_TEST_WEB_URL and DSHGO_TEST_WEB_TOKEN_URL"]
fn real_web_ui_supports_workspace_session_page_and_cancel() {
    let bin = configured_dsh();
    assert_expected_version(&bin);
    let url = std::env::var("DSHGO_TEST_WEB_URL").expect("set DSHGO_TEST_WEB_URL");
    let token_url = std::env::var("DSHGO_TEST_WEB_TOKEN_URL").expect("set DSHGO_TEST_WEB_TOKEN_URL");
    let state = tempfile::tempdir().unwrap();
    std::env::set_var("DSHGO_HOME", state.path());
    std::env::set_var("DSHGO_WEB_URL", &url);
    go_dsh::web::save_token_url(&token_url).expect("save DSH Web token URL");

    let workspace_path = tempfile::tempdir().unwrap();
    let workspace = go_dsh::web::ensure_workspace(workspace_path.path().to_str().expect("UTF-8 workspace path")).expect("create DSH workspace");
    let workspace_id = workspace["workspaceId"].as_str().expect("workspace id");
    let session = go_dsh::web::create_session(workspace_id).expect("create DSH session");
    let session_id = session["sessionId"].as_str().expect("session id");
    let page = go_dsh::web::call(
        "session/page",
        json!({
            "request": {
                "address": { "kind": "session", "sessionId": session_id },
                "throughSeq": 2147483647u32,
                "maxMessages": 1
            }
        }),
    )
    .expect("page DSH session history");
    assert!(page["records"].is_array(), "unexpected session/page response: {page}");
    go_dsh::web::cancel_session(session_id).expect("cancel DSH session");
}
