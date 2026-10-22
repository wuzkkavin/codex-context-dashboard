# Codex Titlebar Meter v0.1.5

修复缺少本地账号授权时无限显示“数据已过期／正在重连”的问题。

- 取数前检查官方 `account/read`，明确区分缺少认证和临时连接失败；认证不可用时清除上一次额度，不显示旧账号数据。
- 新增“需要连接账号 · 点击授权”：点击文字后，由官方 Codex CLI 打开浏览器登录；无需退出正在使用的桌面端。登录需要本人完成，桌面端现有登录不一定能被独立 CLI 复用。
- 使用官方 `auto` 凭据存储模式，由 Codex 管理登录与刷新；本工具不读取、复制、保存令牌，不要求 API Key。授权可能更新共享 CLI／IDE 的登录，选择与桌面端相同账号和工作区。
- 补全 `initialized` 握手，优先解析新版 `rateLimitsByLimitId.codex`，不误用其他额度桶，缺失百分比不再伪装成 100%。
- 保留颜色、窗口跟随和旧缓存清理；取消或失败的授权不伪装为已成功读取。

升级后如果提示需要连接，请点击积分条文字完成官方授权。没有获得授权前不会自动恢复实时额度，这是账号前提，不是已用完额度。尚未授权的环境只验证了认证缺失及安全提示；真实读取应在本人授权后验证。

---

Fixes endless stale/reconnecting messages when a separate local Codex CLI lacks reusable account authorization.

- Preflight `account/read`, separate auth-required from transport errors, and clear previous quota on auth failure.
- Click **Connect account · click to sign in** to start official Codex browser login. Complete it yourself using the same account/workspace as the desktop app. Existing desktop work need not be signed out.
- Use official `auto` credential storage; Codex owns credentials and refresh. The meter never reads, copies or stores tokens and needs no API key. Signing in can update shared CLI/IDE authentication.
- Complete the `initialized` handshake, prefer `rateLimitsByLimitId.codex`, and reject missing percentages instead of showing fake 100% remaining.

Real quota retrieval still requires authorization; cancellation is not reported as a successful connection. On an unauthorized environment only the missing-auth behavior can be verified until the user completes sign-in.

Built by [ConfigCrate](https://configcrate.com/).
