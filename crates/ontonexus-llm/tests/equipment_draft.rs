//! Explicit live probe. Only this synthetic public specification is sent.
//! No profile, grants, user content or business decisions enter the model.
use ontonexus_llm::{ChatMessage, LlmClient};
use serde_json::{json, Value};
#[tokio::test]
#[ignore = "calls the real DeepSeek endpoint with a synthetic equipment specification"]
async fn equipment_draft() -> anyhow::Result<()> {
    let key = std::env::var("DEEPSEEK_API_KEY")?;
    let model = std::env::var("EQUIPMENT_MODEL").unwrap_or_else(|_| "deepseek-flash".into());
    let client = LlmClient::new("https://api.deepseek.com/v1", Some(&key), &model);
    let prompt="把虚构的风机保养规范提取为 JSON。只输出一个对象，禁止 Markdown，禁止评估任何具体设备。运行时长达到 2 小时可安排点检；达到 150 分钟可安排润滑；振动达到 4 mm/s 提示检测；设备状态 locked 时禁止润滑。按输入顺序输出四个键 inspect_min、lubricate_min、vibration_mm_s、block_state，前两项换算为整数分钟，第三项为整数，最后一项保留英文状态。";
    let raw = client
        .chat(&[ChatMessage {
            role: "user".into(),
            content: prompt.into(),
        }])
        .await?;
    let draft: Value = serde_json::from_str(
        raw.trim()
            .trim_start_matches("```json")
            .trim_end_matches("```")
            .trim(),
    )?;
    assert_eq!(
        draft,
        json!({"inspect_min":120,"lubricate_min":150,"vibration_mm_s":4,"block_state":"locked"})
    );
    let path = std::env::var("EQUIPMENT_DRAFT")?;
    let mut file = std::fs::File::create_new(path)?;
    serde_json::to_writer(
        &mut file,
        &json!({"model":model,"prompt":prompt,"raw":raw,"draft":draft}),
    )?;
    println!("verified model={model} draft={draft}");
    Ok(())
}
