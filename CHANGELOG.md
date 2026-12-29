# Changelog

## v0.3.4 (2026-12-29)
- 自更新全面收敛至纯自建更新源 `https://update.booeq.xyz/ClashGate/latest.json`：移除 GitHub Releases 回退、移除关于页「更新凭据」UI 与主线程 `gh`/`git credential` 探测卡顿。
- 增加在途更新检查 Promise 复用与强制 HTTPS `update.booeq.xyz` 白名单及 SHA-256 校验，更新日志改为指向 `CHANGELOG.md`。
- 迁移 `scripts/publish-release.ps1` 至自建更新源 `update.booeq.xyz`。

## v0.3.2 (2026-12-27)
- 加固配置与流量数据持久化：配置与流量记录改为同目录 `.tmp` 原子写入，为 `AppEntry` / `ExtraPattern` 补齐反序列化默认容错
- 优化后台流量采样器：支持读取用户自定义的 `clash_dir_override` 并缓存 Mihomo Named Pipe 连接
- 改进更新器与安全性：移除 `cmd /C start` 改为校验 HTTP/HTTPS 后直接启动，移除硬编码 PAT 路径，自更新脚本补齐 UTF-8 BOM 与重试保护
- 前端跟随系统主题实时响应切换，同步构建脚本与安装器默认版本号

## v0.3.1 (2026-12-27)
- 新增开机自动启动（静默进托盘）开关，支持随 Windows 启动后台持续记录分时段流量

## v0.3.0 (2026-12-27)
- 新增统一「⚙ 设置 → 关于与自动更新」模块：顶栏齿轮快捷入口、设置页底部关于入口与 4 段式关于页（品牌卡片 / 自动更新 / 实用信息 / 落款）
- 支持启动静默检查 GitHub Releases 最新版本并在设置图标与关于入口展示更新红点提示
- 支持私有仓库策略 A 自动鉴权（按环境变量、`gh auth`、`git credential` 与本地忽略凭据路径自动读取）及手动凭据回退
- 支持下载便携单文件 `.exe`、校验 `SHA256SUMS.txt` 并执行原地替换与自动重启

## v0.2.0 (2026-12-27)
- 新增「流量统计」模块：支持今日（24 小时分时段）/ 近 7 天 / 近 30 天汇总统计
- 新增梯子消耗与直连节省双色对比 KPI 卡片与互动堆叠柱状图（悬停查看时段明细与主力软件）
- 新增分软件流量排行，点击任意软件可即时下钻查看该软件在各时间段的流量分布
- 新增系统托盘支持（关闭窗口自动最小化到托盘保持后台轻量记账，可在设置中关闭）
- 优化 Mihomo 管道热重载为 `payload` 内联模式，解决服务模式 `SAFE_PATHS` 报错；精简主界面文字排版

## v0.1.0 (2026-12-27)
- 首次发布 ClashGate Windows 桌面版（Tauri 2 + Clash Verge 风格浅色/深色 UI）
- 支持应用白名单总开关、全走代理与仅海外走代理（国内直连）双档模式
- 支持自动探测 Antigravity / Codex / Edge / Chrome、扫描当前运行进程添加、自定义目录/exe/进程名
- 支持写入 Clash Verge 2.6.0 全局扩展脚本 `profiles/Script.js` 并通过 Mihomo Named Pipe 即时热重载
- 支持自动备份与一键恢复原始 Clash Verge 规则
