//! 手动联调工具：直接调用命令层，验证真实接口与磁贴数据。
//!
//! 用法：`cargo run --example probe`（只读，不写任何设置）

fn main() {
    let command = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "catalog.refresh".to_string());
    let result = c2lab_core::commands::dispatch(&command, &serde_json::json!({}));
    match result {
        Ok(value) => println!("{}", serde_json::to_string_pretty(&value).unwrap()),
        Err(err) => println!("ERROR {}: {}", err.code, err.message),
    }
}
