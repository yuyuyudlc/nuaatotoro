# nuaatotoro

基于 **Rust + Slint** 构建的校园阳光跑 / 早操打卡单体桌面端应用（由原 Next.js + Redis Web 版重构迁移而来）。

## 特性

* **纯单体无外部依赖**：无需 Node.js、无需服务器、无需 Redis；使用本地 `tokio::time::sleep_until` 异步定时器 + `pending_runs.json` 状态持久化完成延迟完跑提交，支持 3 次指数退避重试与重启恢复。
* **模拟机型固定**：支持按学号 SHA-256 确定性固定默认机型，也支持界面下拉手动选择并持久化到本地 `state.json`；早操签到自动复用同一设备 `phoneInfo`。
* **完整风控与时间窗校验**：支持固定路线与无固定路线（内置路线 1 回退）、开跑与预计完跑双端 `Asia/Shanghai` 时间窗校验、同账号防重提交、AR(1) 高斯 GPS 噪声与拟合度计算。
* **早操打卡**：支持 117 字节 UTF-8 分块 RSA PKCS#1 v1.5 加密提交。

## 本地开发与构建

```bash
# 运行单元测试
cargo test

# 开发模式启动桌面端
cargo run

# 构建发布版单文件可执行程序
cargo build --release
```
