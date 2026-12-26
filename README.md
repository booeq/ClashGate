# ClashGate

**Clash Verge Rev 轻量级应用白名单分流伴侣（Windows）**

* **零后台常驻**：平时只需运行原版 Clash Verge；需要修改白名单时打开 ClashGate 勾选并点击「应用并生效」，随后即可关闭。
* **默认 100% 直连**：所有未勾选的软件（迅雷、IDM、网盘、Steam、系统更新等）强制走 `DIRECT`，绝不消耗机场流量。
* **双档分流**：
  * **全走代理**：适合 Antigravity、Codex 等纯海外工具（自动按目录匹配后台子进程）。
  * **仅海外走代理（国内直连）**：适合 Edge、Chrome，海外站点走代理、国内站点与国内下载继续直连。
* **即时热重载 + 一键恢复**：自动写入 Clash Verge 全局扩展脚本 `profiles/Script.js`，并通过 Mihomo Named Pipe 立即热重载；首次修改前自动备份原始 `Script.js`，随时一键还原。
