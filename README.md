# 冰美式邮箱系统

三栏布局的邮箱系统：可自助添加域名、开域名邮箱，**真收信、真发信**（类似 seek.li 的形态）。
左导航（文件夹/标签）、中邮件列表、右邮件详情，移动端已适配。

## 架构

- 前端：Next.js App Router + TypeScript + Tailwind CSS v4 + shadcn/ui
  - 组件为 **shadcn 的 Base UI 基础语法版本**（`components.json` 中 `"style": "base-nova"`，
    组件底层是 `@base-ui/react`，无 Radix 依赖）。
  - 说明：本机环境没有可用的 shadcn MCP，因此组件是用 **shadcn CLI**
    （`shadcn init -b base` + `shadcn add ...`）生成的 Base UI 风格组件，
    不是 MCP 生成的。生成后如需增删组件，继续用 `npx shadcn@latest add <组件>` 即可，
    会自动保持 Base UI 语法。
- 后端：Rust + Axum，REST API，单文件 `backend/src/main.rs`，同进程包含：
  - **SMTP 入站服务器**（自写最小协议实现：EHLO/MAIL FROM/RCPT TO/DATA/RSET/QUIT，
    多收件人、8BITMIME、SIZE；RCPT 校验账号存在，不存在回 550 拒收）
  - **MIME 解析**（自写：encoded-word 头解码、multipart、base64/QP 正文、
    HTML 正文、附件元信息保存文件名/类型/大小，附件内容不落盘）
  - **发信**：查收件域名 MX、直连对方 25 端口投递（自写 SMTP client），
    用发件域名 DKIM 私钥签名（自写 relaxed/relaxed、rsa-sha256）
  - **DKIM 密钥**：添加域名时自动生成 RSA 2048（selector `mail`），私钥存 SQLite
  - **DNS 查询**（自写 DNS over TCP 查 MX/TXT，TCP 不通时回退 DoH dns.google）
  - 账号密码 argon2 哈希存储
- 数据库：SQLite（rusqlite，bundled），首次启动自动建表并写入种子邮件；
  旧库自动迁移补列。种子数据归在演示账号 `vip18@seemail.example` 名下，
  可在设置里删除该账号（连同其邮件）。

## 启动

需要：Node.js + pnpm、Rust（cargo）。

```bash
# 1. 后端（API http://127.0.0.1:8787，SMTP 入站默认 25 端口，数据库 backend/mail.db）
cd backend
ADMIN_USERNAME=admin ADMIN_PASSWORD=<强密码> MAIL_HOSTNAME=mail.yourdomain.com cargo run --release

# 2. 前端（新开终端，默认 http://localhost:3000）
cd frontend
pnpm install
pnpm dev
```

前端 API 地址默认 `http://127.0.0.1:8787`，可用 `frontend/.env.local` 覆盖
（`NEXT_PUBLIC_API_BASE`，见 `.env.example`）。

### 环境变量（后端）

| 变量 | 默认 | 说明 |
|---|---|---|
| `PORT` | `8787` | API 端口 |
| `DATABASE_PATH` | `mail.db` | SQLite 文件 |
| `SMTP_PORT` | `25` | SMTP 入站端口（本地测试可设 `2525`） |
| `SMTP_BIND` | `0.0.0.0` | SMTP 入站监听地址 |
| `MAIL_HOSTNAME` | `mail.localhost` | 本服务器邮件主机名，MX 记录指向它，部署时设为真实主机名 |
| `MAIL_IP` | 空 | 设置后 SPF 记录带 `ip4:<该IP>` |
| `DNS_SERVER` | `8.8.4.4,9.9.9.9` | DNS 查询服务器（TCP 53） |
| `SMTP_RELAY_HOST` | 空 | **仅供本地测试**：`host:port`，发信直投该地址而不是查 MX；生产不要设置 |
| `DOH_INSECURE` | 空 | `1` 时 DoH 回退不校验证书（仅沙箱代理 MITM 时需要，生产不要设置） |
| `GOOGLE_CLIENT_ID` / `GOOGLE_CLIENT_SECRET` | 空 | Google OAuth 应用凭据，配置后才能用 Google 登录接入 Gmail |
| `MICROSOFT_CLIENT_ID` / `MICROSOFT_CLIENT_SECRET` | 空 | Microsoft OAuth 应用凭据，配置后才能用 Microsoft 登录接入 Outlook |
| `MICROSOFT_TENANT` | `common` | Microsoft 租户（common=多租户+个人账户） |
| `OAUTH_REDIRECT_BASE` | `http://127.0.0.1:8787` | OAuth 回调地址前缀，回调为 `{前缀}/api/oauth/{google\|microsoft}/callback`，部署时设为后端公网地址 |
| `OAUTH_FRONTEND_BASE` | `http://127.0.0.1:3000` | OAuth 完成后跳回的前端地址 |
| `ADMIN_USERNAME` / `ADMIN_PASSWORD` | `admin` / `admin` | **首次启动**初始化系统管理员账号用（见「系统登录」）；未设置时用默认 `admin/admin` 并在日志警告，生产必须设置 |

## 系统登录

整个系统有自己的管理员登录（替代 Basic Auth），未登录时前端只显示登录页，后端所有
`/api/*` 返回 401（例外：`POST /api/auth/login` 和 OAuth 回调
`/api/oauth/*/callback`，回调靠 state 防 CSRF；SMTP 入站不受影响，照常收信）。

- **首次启动初始化**：数据库里还没有管理员时，用环境变量
  `ADMIN_USERNAME` / `ADMIN_PASSWORD` 创建管理员（密码 argon2 哈希存 SQLite
  `admin_users` 表）。**未设置时默认 `admin/admin`** 并在启动日志里警告，方便本地
  开发；**生产部署必须在首次启动前设置这两个环境变量**，或首次登录后立刻在
  设置里改密码。
- **已存在管理员时不覆盖**：之后改环境变量重启不会重置密码（防误覆盖）。改密码走
  界面设置弹窗「系统登录」→ 旧密码 + 新密码（至少 6 位），改完其他设备的登录
  自动失效，当前设备保持登录。忘记密码只能直接改数据库 `admin_users` 表
  （删掉该行后重启，会按环境变量/默认值重新初始化）。
- **Session**：登录成功发随机 token 的 cookie `mail_session`
  （`HttpOnly; SameSite=Lax; Path=/`，7 天过期），服务端 `sessions` 表只存
  token 的 SHA-256；退出登录删服务端 session 并清 cookie。前端所有请求带
  `credentials: include`，任意请求 401 自动回登录页。本地前端 `:3000` 跨源调
  后端 `:8787` 靠后端 CORS 带凭据反射具体 Origin；部署时同源经 nginx 反代也
  正常（cookie Path=/）。
- **HTTPS 提醒**：当前是 http 部署，cookie 没设 `Secure`；**上 HTTPS 后应在
  后端 `session_cookie_header` 里给 cookie 加上 `; Secure`**，避免明文链路泄露
  session。

## 使用流程（真邮箱）

1. 界面左上角齿轮（设置）→ 添加域名，如 `example.com`。
2. 按界面给出的清单去 DNS 服务商添加 4 条记录（每条可一键复制值）：
   - `MX @ → mail.yourdomain.com`（优先级 10）——收信
   - `TXT @ → v=spf1 mx -all`——SPF
   - `TXT mail._domainkey → v=DKIM1; k=rsa; p=...`——DKIM 公钥
   - `TXT _dmarc → v=DMARC1; p=none; rua=mailto:dmarc@example.com`——DMARC
   另外 `mail.yourdomain.com` 本身需要一条 A 记录指向服务器 IP。
3. 点「验证解析」，界面实际查 DNS 并逐条显示是否生效。
4. 在该域名下创建邮箱账号（如 `parker@example.com` + 密码）。
5. 左上角账号切换器切到该账号：收件箱收真邮件，写邮件可选发件人真发信
   （DKIM 签名；发送失败会记录原因并在界面显示，不会假装成功）。

注意：真发信要求服务器能直连外网 25 端口且 IP 信誉干净（PTR 反解、未进黑名单），
否则会被对方拒收或进垃圾箱——这是部署环境问题，代码按直连 MX 实现。

## 功能

- 系统登录：管理员账号（首次启动环境变量初始化，默认 admin/admin）、session cookie、改密码、退出登录
- 域名管理：添加/删除、DKIM 密钥自动生成、DNS 记录清单一键复制、验证解析（真实查询）
- 账号管理：域名下创建/删除邮箱账号，argon2 密码哈希；账号切换，邮件按账号隔离
- 真收信：SMTP 入站，MIME 解析（主题/发件人/纯文本+HTML/附件元信息）
- 真发信：查 MX 直连投递 + DKIM 签名，失败原因可见
- 文件夹：收件箱 / 星标邮件 / 草稿箱 / 已发送 / 已归档 / 稍后提醒 / 已删除 / 垃圾邮件（带未读数）
- 标签：个人 / 垃圾邮件 / 工作 / 已存档 / 重要（彩色圆点，点击筛选）
- 邮件列表：全部/未读切换、搜索（发件人/主题/内容）、筛选菜单、刷新
- 邮件详情：星标、标为已读/未读、归档/移回收件箱、删除（已删除里再删为彻底删除）、
  附件列表、发送失败原因
- 写邮件弹窗：可选发件账号，发送（真投递）/ 存草稿
- 深色模式：左上角月亮图标切换（next-themes），导航栏可收起，移动端抽屉+全屏详情
- 空文件夹显示「这里暂时空着」，未选邮件时右栏显示信封空状态

## API

除 `POST /api/auth/login` 与 OAuth 回调外，所有接口都要求登录 session cookie，
未登录返回 401 `{"error":"未登录"}`。

| 方法 | 路径 | 说明 |
|---|---|---|
| POST | `/api/auth/login` | 管理员登录 `{username,password}`，成功发 session cookie；失败 401（不区分账号不存在/密码错） |
| POST | `/api/auth/logout` | 退出登录：删服务端 session、清 cookie |
| GET | `/api/auth/me` | 当前登录管理员 `{username}`，未登录 401 |
| POST | `/api/auth/change-password` | 改管理员密码 `{old_password,new_password}`（新密码至少 6 位；旧密码错返回 400；其他 session 失效） |
| GET | `/api/health` | 健康检查（需登录） |
| GET/POST | `/api/domains` | 域名列表（含 DNS 记录清单）/ 添加域名 `{name}` |
| DELETE | `/api/domains/{id}` | 删除域名（域名下有账号时拒绝） |
| POST | `/api/domains/{id}/verify` | 实际查 DNS，逐条返回期望/查到/是否生效 |
| GET/POST | `/api/accounts` | 账号列表 / 创建账号 `{domain_id, local_part, password}` |
| POST | `/api/accounts/external` | 接入外部邮箱 `{provider, address, password, imap_host, imap_port, imap_ssl, smtp_host, smtp_port, smtp_security}`；先验证 IMAP 登录，成功后自动同步 |
| GET | `/api/oauth/status` | Google/Microsoft OAuth 是否已配置、回调地址、未配置时的注册提示 |
| GET | `/api/oauth/{google\|microsoft}/start` | 生成授权 URL（授权码流程 + PKCE，state 防 CSRF）；未配置凭据返回明确提示 |
| GET | `/api/oauth/{google\|microsoft}/callback?code=&state=` | 授权回调：换 token、建账号、自动同步，跳回前端显示成功/失败 |
| POST | `/api/accounts/{id}/sync` | 手动同步外部账号收件箱最近 50 封（按 Message-ID/UID 去重） |
| DELETE | `/api/accounts/{id}` | 删除账号（连同其邮件；外部账号连同同步邮件一起删） |
| GET | `/api/emails?account_id=&folder=&label=&starred=&unread=&q=` | 邮件列表（筛选/搜索） |
| GET | `/api/emails/{id}` | 邮件详情 |
| POST | `/api/emails` | 写邮件 `{from_account_id?, to_addr, subject, body, draft}`；非草稿真投递，结果看 `delivery_status`/`delivery_error` |
| PATCH | `/api/emails/{id}` | `{is_read?, is_starred?, folder?}` |
| DELETE | `/api/emails/{id}` | 移入已删除；在已删除中则彻底删除 |
| GET | `/api/folders?account_id=` | 文件夹列表（含计数/未读数） |
| GET | `/api/labels?account_id=` | 标签列表（含计数） |

## 接入外部邮箱（Outlook / Gmail / QQ / 163 / 自定义）

设置弹窗「接入外部邮箱」里选服务商预设，填邮箱地址 + 授权码/应用专用密码即可，
服务器地址/端口/加密方式可改。预设：

| 服务商 | IMAP | SMTP 提交 | 凭据 |
|---|---|---|---|
| Outlook | outlook.office365.com:993 SSL | smtp.office365.com:587 STARTTLS | 应用密码 |
| Gmail | imap.gmail.com:993 SSL | smtp.gmail.com:465 SSL | 应用专用密码（需开两步验证） |
| QQ 邮箱 | imap.qq.com:993 SSL | smtp.qq.com:465 SSL | 授权码（设置 → 账户 → 开启 IMAP/SMTP 后生成） |
| 163 邮箱 | imap.163.com:993 SSL | smtp.163.com:465 SSL | 授权码（设置 → POP3/SMTP/IMAP → 开启 IMAP 后新增） |

- 收信：自写 IMAP 客户端（LOGIN / ID / SELECT / UID SEARCH / UID FETCH BODY.PEEK[]，
  含 163/QQ 要求的 ID 命令），接入时自动同步、也可手动点「同步」，拉收件箱最近 50 封，
  按 Message-ID / UID 去重，已读/星标状态一并同步。同步失败把服务器真实错误显示出来。
- 发信：从外部账号写邮件走其 SMTP 提交服务器（465 SSL / 587 STARTTLS / 明文，AUTH LOGIN）；
  本地域名账号仍走查 MX 直连 + DKIM 签名。
- 凭据存储：授权码用 AES-256-GCM 加密后存 SQLite，不回显、不进日志。密钥来自环境变量
  `MAIL_SECRET`；未设置时在数据库同目录生成 `.mail-secret`（0600）。注意：密钥文件和数据库
  放在同一台机器上，加密主要防数据库文件单独泄露；生产环境建议用 `MAIL_SECRET` 并妥善保管，
  两者都丢了已接入账号需要重新接入。`MAIL_TLS_INSECURE=1` 仅供本地自签证书测试，生产不要开。
- **OAuth2 登录接入（Gmail / Outlook）**：设置弹窗点「用 Google 登录」/「用 Microsoft 登录」
  走授权码流程 + PKCE，回来自动建账号并同步；IMAP 用 `AUTHENTICATE XOAUTH2`、SMTP 提交用
  `AUTH XOAUTH2`，access_token 过期自动用 refresh_token 刷新，刷新失败会提示重新授权。
  access/refresh token 同样 AES-256-GCM 加密存储。QQ/163 没有公开的 OAuth 邮箱接入，
  这两家仍用授权码，界面已注明。OAuth 需要你自己先注册应用拿凭据（见下节），
  未配置时界面和 API 都会明确提示，不会假装能直接登录。

## OAuth 登录接入（Gmail / Outlook）配置

OAuth 必须用你自己注册的应用凭据，代码里没有内置 client id/secret。

### Google（Gmail）

1. [Google Cloud Console](https://console.cloud.google.com/) 建项目，启用 **Gmail API**。
2. 「OAuth 同意屏幕」填应用信息；测试阶段把你的 Gmail 加为测试用户
   （`https://mail.google.com/` 是受限 scope，正式对外发布需要 Google 审核，
   自己用加测试用户即可）。
3. 「凭据」→ 创建 OAuth 客户端 ID → 类型选 **Web 应用**，
   授权重定向 URI 填 `{OAUTH_REDIRECT_BASE}/api/oauth/google/callback`
   （本地默认 `http://127.0.0.1:8787/api/oauth/google/callback`）。
4. 把 client id/secret 设到后端环境变量 `GOOGLE_CLIENT_ID` / `GOOGLE_CLIENT_SECRET` 并重启后端。
5. 设置弹窗点「用 Google 登录」，授权后自动接入并同步。
   Scope：`https://mail.google.com/ openid email`（IMAP/SMTP XOAUTH2 需要 mail.google.com）。

### Microsoft（Outlook）

1. [Azure 门户](https://portal.azure.com/) → Microsoft Entra ID → 应用注册 → 新注册，
   账户类型选「任何组织目录中的帐户和个人 Microsoft 帐户」。
2. 身份验证 → 添加平台 → Web，重定向 URI 填
   `{OAUTH_REDIRECT_BASE}/api/oauth/microsoft/callback`
   （本地默认 `http://127.0.0.1:8787/api/oauth/microsoft/callback`）。
3. API 权限 → 添加权限 → Office 365 Exchange Online → 委派权限：
   `IMAP.AccessAsUser.All`、`SMTP.Send`（openid/email/offline_access 授权时自动带）。
4. 证书和密码 → 新建客户端密码；把应用程序（客户端）ID 和密码值设到后端环境变量
   `MICROSOFT_CLIENT_ID` / `MICROSOFT_CLIENT_SECRET` 并重启（租户默认 `common`，
   可用 `MICROSOFT_TENANT` 改）。
5. 设置弹窗点「用 Microsoft 登录」，授权后自动接入并同步。

### 说明与限制

- 回调地址必须与注册应用时填的完全一致；部署到公网时把 `OAUTH_REDIRECT_BASE`
  设为后端公网地址（Google 要求 https，localhost/127.0.0.1 例外），
  `OAUTH_FRONTEND_BASE` 设为前端地址。
- 只同步 INBOX 最近 50 封、不回写已读/删除到外部服务器、附件只存元信息，
  与授权码接入一致。refresh_token 被撤销/过期时同步和发信会报错并提示重新授权，
  重新点登录即可更新令牌（同邮箱 OAuth 账号会复用，不会重复建）。
- 本地测试覆盖（生产不要设置）：`GOOGLE_AUTH_ENDPOINT` / `GOOGLE_TOKEN_ENDPOINT` /
  `GOOGLE_USERINFO_ENDPOINT` / `MICROSOFT_AUTH_ENDPOINT` / `MICROSOFT_TOKEN_ENDPOINT`
  可把 OAuth 端点指向本地假服务器；`GOOGLE_IMAP_HOST` 等
  `GOOGLE_/MICROSOFT_IMAP_HOST|PORT|SSL`、`GOOGLE_/MICROSOFT_SMTP_HOST|PORT|SECURITY`
  可覆盖 OAuth 账号的 IMAP/SMTP 服务器（默认真实预设）。

## 未实现

- **本机 IMAP 服务未实现**：自有域名邮箱还不能用手机邮件 App 以 IMAP 接入，只能用网页版；
  上面的 IMAP 是「客户端同步外部邮箱」。后续接法：后端加 IMAP 服务（如基于
  `imap-codec` 自写，或把存储层换成 Stalwart/Mailcow 这类现成邮件服务器再对接），
  账号密码已是 argon2 哈希，可直接用于 IMAP LOGIN 校验。
- SMTP 入站无 STARTTLS、无垃圾过滤（SPF/DKIM 校验、灰名单等未做），
  附件只存元信息不存内容；发信只支持纯文本正文、无附件发送。
- 无登录鉴权：界面/API 默认可信环境使用，公网部署前需加认证。

## 结构

```
mail-system/
├── backend/            # Rust + Axum + SQLite + SMTP 收发
│   ├── Cargo.toml
│   └── src/main.rs     # 全部后端：建表/迁移、域名/账号、DNS、DKIM、SMTP、REST API
└── frontend/           # Next.js + shadcn/ui (Base UI)
    ├── app/page.tsx    # 三栏邮箱界面 + 域名/账号设置弹窗
    ├── components/ui/  # shadcn Base UI 组件
    └── lib/api.ts      # 后端 API 客户端
```

重置数据：删掉 `backend/mail.db` 后重启后端，会重新写入种子邮件。
