//! Check the bundled Git workflows without a remote or a model.
use kk_agent::{tools, workspace::RunCtl, Runtime};
use kk_core::SkillActivation;
use kk_home::{Home, Source};
use serde_json::{json, Value};

const GIT_SKILLS: [&str; 2] = ["auto-push-git-updates", "github-project-workflow"];

#[tokio::test]
async fn fresh_install_offers_git_skills_without_granting_tools() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let home = Home::open(&tmp.path().join("home"), &tmp.path().join("cache"))?;
    let rt = Runtime::new(home)?;
    let library = rt.home.skills()?;
    for name in GIT_SKILLS {
        let mut entries = library.iter().filter(|(skill, _)| skill.name == name);
        let (skill, source) = entries.next().unwrap();
        assert!(entries.next().is_none());
        assert_eq!(*source, Source::Builtin);
        assert!(skill.tools.is_empty());
        assert_eq!(rt.activation(name), SkillActivation::OnDemand);
        assert!(!rt.home.skills_dir().join(name).exists());
    }
    for template in ["general", "software-dev"] {
        let ws = rt.create_workspace(template, template, "").await?;
        let local = ws.skills()?;
        for name in GIT_SKILLS {
            let skill = rt.home.skill(name)?.unwrap();
            assert!(local.contains(&skill));
            assert!(!ws.manifest().preload.contains(&skill.name));
        }
    }
    Ok(())
}

#[tokio::test]
async fn new_workspaces_use_one_decision_for_direct_main_pushes() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let home = Home::open(&tmp.path().join("home"), &tmp.path().join("cache"))?;
    let rt = Runtime::new(home)?;
    let ws = rt.create_workspace("Git", "software-dev", "").await?;
    for name in GIT_SKILLS {
        let skill = ws.find_skill(name)?.unwrap();
        for instruction in [
            "directly to `main`",
            "ledger_search",
            "ask once",
            "ledger_record",
            "Do not ask again",
            "Never force a push",
        ] {
            assert!(
                skill.body.contains(instruction),
                "{name} lacks {instruction}"
            );
        }
    }
    let push = ws.find_skill(GIT_SKILLS[0])?.unwrap();
    assert!(push
        .body
        .contains("git push --no-follow-tags <remote> HEAD:refs/heads/main"));
    assert!(push.body.contains("git ls-remote <remote> refs/heads/main"));
    let github = ws.find_skill(GIT_SKILLS[1])?.unwrap();
    assert!(github.body.contains(GIT_SKILLS[0]));
    Ok(())
}

#[tokio::test]
async fn prompts_list_each_skill_once_and_keep_shared_discovery() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let home = Home::open(&tmp.path().join("home"), &tmp.path().join("cache"))?;
    home.save_engines_raw(
        "[[engine]]\nid = 'mock'\nbase_url = 'http://127.0.0.1:9/v1'\nmodel = 'test'\n",
    )?;
    let rt = Runtime::new(home)?;
    let ws = rt.create_workspace("Skills", "general", "mock").await?;
    let agent = ws.main_agent()?;
    let engine = rt.chat_engine(&ws.settings(), None).await?;

    // A workspace copy takes priority over a newer library description.
    let mut shared = rt.home.skill(GIT_SKILLS[0])?.unwrap();
    shared.description = "Changed library description".into();
    rt.home.save_skill(&shared)?;
    shared.name = "extra-shared-skill".into();
    rt.home.save_skill(&shared)?;

    let before = rt.rules();
    let mut next = before.clone();
    next.modes
        .insert(GIT_SKILLS[1].into(), SkillActivation::Always);
    {
        let _guard = rt.skill_guard.lock().await;
        rt.save_rules(&before, next)?;
    }
    for view in [
        kk_agent::agent::inspect(&ws).await?,
        kk_agent::codex::inspect(&ws, &agent, &engine).await?,
        kk_agent::claude::inspect(&ws, &agent, &engine).await?,
    ] {
        let prompt = view["system_prompt"].as_str().unwrap();
        let names = prompt.split_once("## Shared skills").unwrap().1;
        assert!(!names.contains(GIT_SKILLS[0]));
        assert!(!names.contains(GIT_SKILLS[1]));
        assert_eq!(names.matches(&shared.name).count(), 1);
        assert!(prompt.contains(&ws.find_skill(GIT_SKILLS[0])?.unwrap().description));
        assert!(prompt.contains("## Standing skill: github-project-workflow"));
        assert!(!prompt.contains("Changed library description"));
    }
    Ok(())
}

#[tokio::test]
async fn git_skills_support_search_overrides_and_disable() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let home = Home::open(&tmp.path().join("home"), &tmp.path().join("cache"))?;
    let original = home.skill(GIT_SKILLS[0])?.unwrap();
    let mut custom = original.clone();
    custom.body = "Use the project branch.\n".into();
    home.save_skill(&custom)?;
    let rt = Runtime::new(home)?;
    // This template has no local Git skills. Search must work before the first load.
    let ws = rt
        .create_workspace("Other", "reverse-engineering", "")
        .await?;
    let ctl = RunCtl::detached();
    let ctx = tools::ToolCtx {
        agent: ws.main_agent()?,
        ws: ws.clone(),
        cancel: ctl.cancel.clone(),
        ctl,
        call_id: "git-skills".into(),
        read_only: false,
    };
    let tools = tools::all();
    let search = tools.iter().find(|t| t.name() == "search_skills").unwrap();
    let load = tools.iter().find(|t| t.name() == "use_skill").unwrap();
    let results: Value = serde_json::from_str(&search.run(&ctx, json!({"query":"git"})).await?)?;
    for name in GIT_SKILLS {
        let matches: Vec<_> = results["skills"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|entry| entry["name"] == name)
            .collect();
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0]["copy"], "available");
        let skill = rt.home.skill(name)?.unwrap();
        let body = load.run(&ctx, json!({"name":name})).await?;
        assert!(body.contains(skill.body.trim()));
    }
    assert!(rt.home.delete_skill(&original.name)?);
    assert_eq!(rt.home.skill(&original.name)?, Some(original));
    assert_eq!(ws.find_skill(&custom.name)?, Some(custom.clone()));

    let _guard = rt.skill_guard.lock().await;
    let before = rt.rules();
    let mut next = before.clone();
    next.modes
        .insert(custom.name.clone(), SkillActivation::Disabled);
    rt.save_rules(&before, next)?;
    let hidden = search.run(&ctx, json!({"query":"git"})).await?;
    assert!(!hidden.contains(&custom.name));
    assert!(hidden.contains(GIT_SKILLS[1]));
    assert!(load.run(&ctx, json!({"name":custom.name})).await.is_err());
    Ok(())
}
