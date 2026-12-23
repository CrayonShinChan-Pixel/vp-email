# 冰美式邮箱系统（本地版）

三栏布局的邮箱系统代码项目：左导航（文件夹/标签）、中邮件列表、右邮件详情。
本地邮件数据，**不接真实 SMTP/IMAP**，发送的邮件存入「已发送」，草稿存入「草稿箱」。

## 技术栈

- 前端：Next.js App Router + TypeScript + Tailwind CSS v4 + shadcn/ui
  - 组件为 **shadcn 的 Base UI 基础语法版本**（`components.json` 中 `"style": "base-nova"`，
    组件底层是 `@base-ui/react`，无 Radix 依赖）。
  - 说明：本机环境没有可用的 shadcn MCP，因此组件是用 **shadcn CLI**
    （`shadcn init -b base` + `shadcn add ...`）生成的 Base UI 风格组件，
    不是 MCP 生成的。生成后如需增删组件，继续用 `npx shadcn@latest add <组件>` 即可，
    会自动保持 Base UI 语法。
- 后端：Rust + Axum，REST API
- 数据库：SQLite（rusqlite，bundled），首次启动自动建表并写入种子邮件

## 启动

需要：Node.js + pnpm、Rust（cargo）。

```bash
# 1. 后端（默认 http://127.0.0.1:8787，数据库文件 backend/mail.db）
cd backend
cargo run
# 可选环境变量：PORT=8787 DATABASE_PATH=mail.db

# 2. 前端（新开终端，默认 http://localhost:3000）
cd frontend
pnpm install
pnpm dev
```

前端 API 地址默认 `http://127.0.0.1:8787`，可用 `frontend/.env.local` 覆盖：

```
NEXT_PUBLIC_API_BASE=http://127.0.0.1:8787
```

## 功能

- 文件夹：收件箱 / 星标邮件 / 草稿箱 / 已发送 / 已归档 / 稍后提醒 / 已删除 / 垃圾邮件（带未读数）
- 标签：个人 / 垃圾邮件 / 工作 / 已存档 / 重要（彩色圆点，点击筛选）
- 邮件列表：全部/未读切换、搜索（发件人/主题/内容）、筛选菜单、刷新
- 邮件详情：星标、标为已读/未读、归档/移回收件箱、删除（已删除里再删为彻底删除）
- 写邮件弹窗：发送（进已发送）/ 存草稿（进草稿箱）
- 深色模式：左上角月亮图标切换（next-themes），导航栏可收起
- 空文件夹显示「这里暂时空着」，未选邮件时右栏显示信封空状态

## API

| 方法 | 路径 | 说明 |
|---|---|---|
| GET | `/api/health` | 健康检查 |
| GET | `/api/emails?folder=&label=&starred=&unread=&q=` | 邮件列表（筛选/搜索） |
| GET | `/api/emails/{id}` | 邮件详情 |
| POST | `/api/emails` | 写邮件 `{to_addr, subject, body, draft}` |
| PATCH | `/api/emails/{id}` | `{is_read?, is_starred?, folder?}` |
| DELETE | `/api/emails/{id}` | 移入已删除；在已删除中则彻底删除 |
| GET | `/api/folders` | 文件夹列表（含计数/未读数） |
| GET | `/api/labels` | 标签列表（含计数） |

## 结构

```
mail-system/
├── backend/            # Rust + Axum + SQLite
│   ├── Cargo.toml
│   └── src/main.rs     # 全部后端：建表、种子数据、REST API
└── frontend/           # Next.js + shadcn/ui (Base UI)
    ├── app/page.tsx    # 三栏邮箱界面
    ├── components/ui/  # shadcn Base UI 组件
    └── lib/api.ts      # 后端 API 客户端
```

重置数据：删掉 `backend/mail.db` 后重启后端，会重新写入种子邮件。
