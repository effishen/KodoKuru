//! Move the effective skill library between isolated installations.
mod common;
use common::*;
use reqwest::StatusCode;
use serde_json::{json, Value};

const EXPORT: &str = "/skill-library/export";
const IMPORT: &str = "/skill-library/import";

async fn admin(api: &Api) -> Who {
    api.post(
        None,
        "/setup",
        json!({"code":"123456","password":"local-admin-password"}),
    )
    .await
    .2
    .unwrap()
}

fn entry(name: &str, body: &str) -> Value {
    json!({"name":name,"description":"Use when checking a package.","tools":["state"],"body":body,"activation":"on_demand"})
}

async fn save(api: &Api, root: &Who, name: &str, body: &str) {
    let (status, result) = api
        .put(root, &format!("/skills/{name}"), entry(name, body))
        .await;
    assert_eq!(status, StatusCode::OK, "{result}");
}

async fn export(api: &Api, root: &Who) -> Value {
    let (status, file) = api.get(root, EXPORT).await;
    assert_eq!(status, StatusCode::OK, "{file}");
    file
}

async fn preview(api: &Api, root: &Who, request: &Value) -> Value {
    let (status, result, _) = api.post(Some(root), IMPORT, request.clone()).await;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert_eq!(result["applied"], false);
    assert!(result["revision"].is_string());
    result
}

async fn apply(api: &Api, root: &Who, mut request: Value, plan: &Value) {
    request["expected"] = plan["revision"].clone();
    let (status, result, _) = api.post(Some(root), IMPORT, request).await;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert_eq!(result["applied"], true);
}

#[tokio::test]
async fn merge_then_replace_keeps_workspaces_private_and_builtins_updatable() {
    let (_src, source, sr) = start().await;
    let src = admin(&source).await;
    save(&source, &src, "common", "Use the new instructions.").await;
    save(&source, &src, "added", "Test the package.").await;
    save(&source, &src, "debugging", "Custom debugging procedure.").await;
    let before = sr.rules();
    let mut next = before.clone();
    next.instructions = "Private global instructions".into();
    next.modes
        .insert("added".into(), kk_core::SkillActivation::Disabled);
    next.modes
        .insert("common".into(), kk_core::SkillActivation::Always);
    {
        let _guard = sr.skill_guard.lock().await;
        sr.save_rules(&before, next).unwrap();
    }
    let bundle = export(&source, &src).await;
    assert_eq!(
        bundle["skills"].as_array().unwrap().len(),
        kk_core::builtin::skills().len() + 2
    );
    assert!(!bundle.to_string().contains("Private global instructions"));
    let (_dst, target, rt) = start().await;
    let root = admin(&target).await;
    save(&target, &root, "common", "Keep this local version.").await;
    save(&target, &root, "leftover", "Old version.").await;
    save(&target, &root, "leftover", "Only on the destination.").await;
    save(&target, &root, "implementation", "Override to remove.").await;
    let ws = rt.create_workspace("Work", "general", "").await.unwrap();
    let local = ws.find_skill("leftover").unwrap().unwrap();
    let old = export(&target, &root).await;
    let merge = json!({"mode":"merge","bundle":bundle});
    let plan = preview(&target, &root, &merge).await;
    assert_eq!(plan["added"], json!(["added"]));
    assert_eq!(plan["removed"], json!([]));
    assert!(plan["updated"]
        .as_array()
        .unwrap()
        .contains(&json!("common")));
    assert_eq!(export(&target, &root).await, old);
    apply(&target, &root, merge.clone(), &plan).await;
    let merged = export(&target, &root).await;
    assert!(merged.to_string().contains("Only on the destination."));
    assert!(merged.to_string().contains("Use the new instructions."));
    assert_eq!(rt.rules().instructions, "");
    assert_eq!(rt.activation("added"), kk_core::SkillActivation::Disabled);
    assert_eq!(rt.activation("common"), kk_core::SkillActivation::Always);
    assert_eq!(
        kk_home::skill_history(&rt.home.skills_dir(), "common").len(),
        1
    );
    assert!(!rt
        .home
        .skills_dir()
        .join("implementation/SKILL.md")
        .exists());
    assert!(!rt.home.skills_dir().join("environments").exists());
    assert!(rt.home.skills_dir().join("debugging/SKILL.md").is_file());
    let again = preview(&target, &root, &merge).await;
    assert_eq!(again["updated"], json!([]));
    let replace = json!({"mode":"replace","bundle":bundle});
    let plan = preview(&target, &root, &replace).await;
    assert_eq!(plan["removed"], json!(["leftover"]));
    assert_eq!(export(&target, &root).await, merged);
    apply(&target, &root, replace, &plan).await;
    assert_eq!(export(&target, &root).await, bundle);
    assert!(!rt.home.skills_dir().join("leftover").exists());
    assert_eq!(ws.find_skill("leftover").unwrap().unwrap(), local);
    assert_eq!(
        ws.find_skill("debugging").unwrap().unwrap(),
        kk_core::builtin::skills()
            .into_iter()
            .find(|s| s.name == "debugging")
            .unwrap()
    );
    let disk = kk_home::Home::open(&rt.home.root, &rt.home.cache).unwrap();
    assert_eq!(disk.settings.skill_rules, rt.rules());
}

#[tokio::test]
async fn only_admins_can_transfer_and_an_import_cannot_outlive_its_preview() {
    let (_d, api, rt) = start().await;
    let root = admin(&api).await;
    api.post(
        Some(&root),
        "/users",
        json!({"name":"bob","role":"member","password":"bob-password"}),
    )
    .await;
    let bob = api.login("bob", "bob-password").await.1.unwrap();
    let bundle = export(&api, &root).await;
    let mut request = json!({"mode":"merge","bundle":bundle});
    request["bundle"]["skills"] = json!([entry("new", "Check this.")]);
    for user in [None, Some(&bob)] {
        assert!(!api
            .call(user, reqwest::Method::GET, EXPORT, None)
            .await
            .0
            .is_success());
        assert!(!api.post(user, IMPORT, request.clone()).await.0.is_success());
    }
    let plan = preview(&api, &root, &request).await;
    request["expected"] = plan["revision"].clone();
    assert!(!api
        .post(Some(&bob), IMPORT, request.clone())
        .await
        .0
        .is_success());
    request["mode"] = json!("replace");
    assert_eq!(
        api.post(Some(&root), IMPORT, request.clone()).await.0,
        StatusCode::CONFLICT
    );
    request["mode"] = json!("merge");
    let mut changed = request.clone();
    changed["bundle"]["skills"][0]["body"] = json!("Changed.");
    assert_eq!(
        api.post(Some(&root), IMPORT, changed).await.0,
        StatusCode::CONFLICT
    );
    save(&api, &root, "another", "A concurrent edit.").await;
    assert_eq!(
        api.post(Some(&root), IMPORT, request).await.0,
        StatusCode::CONFLICT
    );
    assert!(rt.home.skill("another").unwrap().is_some());
    assert!(rt.home.skill("new").unwrap().is_none());
}

#[cfg(unix)]
#[tokio::test]
async fn transfer_rejects_links_and_preserves_files_outside_skill_definitions() {
    let (_dir, api, rt) = start().await;
    let root = admin(&api).await;
    let before = export(&api, &root).await;
    save(&api, &root, "example", "Demo.").await;
    let folder = rt.home.skills_dir().join("example");
    let file = folder.join("SKILL.md");
    let link = folder.join("link");
    let notes = folder.join("notes.txt");
    std::fs::write(&notes, "Keep these notes").unwrap();
    let request = json!({"mode":"replace","bundle":before});
    let plan = preview(&api, &root, &request).await;
    std::os::unix::fs::symlink(&notes, &link).unwrap();
    let mut attempt = request.clone();
    attempt["expected"] = plan["revision"].clone();
    assert_eq!(
        api.post(Some(&root), IMPORT, attempt).await.0,
        StatusCode::BAD_REQUEST
    );
    assert!(file.exists());
    std::fs::remove_file(&link).unwrap();
    apply(&api, &root, request, &plan).await;
    assert!(!file.exists());
    assert_eq!(std::fs::read_to_string(&notes).unwrap(), "Keep these notes");
    // Do not silently skip a local file that the normal catalog cannot read.
    std::fs::write(&file, "invalid definition").unwrap();
    assert_eq!(api.get(&root, EXPORT).await.0, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn invalid_imports_leave_skills_and_rules_intact() {
    let (_d, api, rt) = start().await;
    let root = admin(&api).await;
    save(&api, &root, "original", "Do not lose this.").await;
    let before = export(&api, &root).await;
    let original = entry("new", "First entry.");
    let mut wrong_tools = entry("second", "Test.");
    wrong_tools["tools"] = json!(["unknown"]);
    let mut huge = entry("large", &"a".repeat(33000));
    huge["activation"] = json!("always");
    let mut huge2 = huge.clone();
    huge2["name"] = json!("large2");
    for entries in [
        json!([]),
        json!([original, original]),
        json!([original, entry("../other", "Bad name.")]),
        json!([original, entry("empty", " ")]),
        json!([original, entry("secret", "password = example-password")]),
        json!([original, wrong_tools]),
        json!([huge, huge2]),
    ] {
        let mut request = json!({"mode":"replace","bundle":before});
        request["bundle"]["skills"] = entries;
        assert_eq!(
            api.post(Some(&root), IMPORT, request).await.0,
            StatusCode::BAD_REQUEST
        );
    }
    let mut request = json!({"mode":"replace","bundle":before});
    request["bundle"]["version"] = json!(2);
    assert_eq!(
        api.post(Some(&root), IMPORT, request).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(export(&api, &root).await, before);
    assert!(rt.rules().modes.is_empty());
}

#[tokio::test]
async fn replace_disables_missing_builtins_and_recovers_after_failed_settings_write() {
    let (_d, api, rt) = start().await;
    let root = admin(&api).await;
    save(&api, &root, "only-here", "Existing.").await;
    save(&api, &root, "debugging", "Existing override.").await;
    let before = export(&api, &root).await;
    let mut request = json!({"mode":"replace","bundle":before});
    request["bundle"]["skills"] = json!([entry("fresh", "New.")]);
    let plan = preview(&api, &root, &request).await;
    assert!(plan["disabled_builtins"]
        .as_array()
        .unwrap()
        .contains(&json!("debugging")));

    let path = rt.home.settings_path();
    let settings = std::fs::read(&path).unwrap();
    std::fs::write(&path, "invalid toml").unwrap();
    let mut attempt = request.clone();
    attempt["expected"] = plan["revision"].clone();
    assert_eq!(
        api.post(Some(&root), IMPORT, attempt).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(export(&api, &root).await, before);
    assert!(rt.rules().modes.is_empty());
    std::fs::write(&path, &settings).unwrap();

    apply(&api, &root, request, &plan).await;
    assert_eq!(
        rt.activation("debugging"),
        kk_core::SkillActivation::Disabled
    );
    assert!(!rt.home.skills_dir().join("debugging/SKILL.md").exists());
    assert!(rt.home.skill("only-here").unwrap().is_none());
    assert!(rt.home.skill("fresh").unwrap().is_some());
    assert!(std::fs::read_dir(&rt.home.root).unwrap().all(|e| !e
        .unwrap()
        .file_name()
        .to_string_lossy()
        .starts_with(".skill-import-")));
}
