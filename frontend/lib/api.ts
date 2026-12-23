export const API_BASE =
  process.env.NEXT_PUBLIC_API_BASE ?? "http://127.0.0.1:8787";

export interface Email {
  id: string;
  account_id: string;
  folder: string;
  from_name: string;
  from_addr: string;
  to_addr: string;
  subject: string;
  body: string;
  html_body: string;
  attachments: { filename: string; content_type: string; size: number }[];
  snippet: string;
  is_read: boolean;
  is_starred: boolean;
  labels: string[];
  delivery_status: string; // received|sent|draft|failed
  delivery_error: string;
  created_at: string;
}
export interface FolderInfo { key: string; name: string; count: number; unread: number }
export interface LabelInfo { key: string; name: string; color: string; count: number }
export interface DnsRecord { type: string; host: string; value: string; priority: number | null; purpose: string }
export interface Domain {
  id: string; name: string; dkim_selector: string; dkim_public_key: string;
  created_at: string; records: DnsRecord[];
}
export interface Account {
  id: string; domain_id: string | null; address: string; is_demo: boolean; created_at: string;
  kind: string; // local|external
  provider: string; // outlook|gmail|qq|163|custom|''
  imap_host: string; imap_port: number; imap_ssl: boolean;
  smtp_host: string; smtp_port: number; smtp_security: string;
  last_sync_at: string; last_sync_error: string;
  auth_type: string; // password|oauth
}
export interface OAuthProviderStatus { provider: string; name: string; configured: boolean; redirect_uri: string; hint: string }
export interface OAuthStatus { google: OAuthProviderStatus; microsoft: OAuthProviderStatus }
export interface SyncResult { fetched: number; inserted: number; skipped: number }
export interface CreateExternalReq {
  provider: string; address: string; password: string; username?: string;
  imap_host: string; imap_port: number; imap_ssl: boolean;
  smtp_host: string; smtp_port: number; smtp_security: string;
}
export interface AuthUser { username: string }
export interface VerifyItem {
  type: string; host: string; expected: string; found: string[]; ok: boolean; note: string;
}

// 任意请求 401（session 过期/未登录）时通知页面回登录页；登录接口本身的 401 是密码错误，不触发。
let unauthorizedHandler: (() => void) | null = null;
export function setUnauthorizedHandler(fn: (() => void) | null) {
  unauthorizedHandler = fn;
}

async function req<T>(path: string, init?: RequestInit): Promise<T> {
  const r = await fetch(`${API_BASE}${path}`, {
    headers: { "Content-Type": "application/json" },
    // 跨源（前端 :3000 → 后端 :8787）也要带 session cookie；同源部署同样适用
    credentials: "include",
    ...init,
  });
  if (r.status === 401 && path !== "/api/auth/login") {
    unauthorizedHandler?.();
  }
  if (!r.ok) {
    let msg = `${r.status} ${path}`;
    try {
      const j = await r.json();
      if (j?.error) msg = j.error;
    } catch { /* ignore */ }
    throw new Error(msg);
  }
  return (r.status === 204 ? undefined : await r.json()) as T;
}

export const api = {
  me: () => req<AuthUser>("/api/auth/me"),
  login: (username: string, password: string) =>
    req<AuthUser>("/api/auth/login", { method: "POST", body: JSON.stringify({ username, password }) }),
  logout: () => req<{ ok: boolean }>("/api/auth/logout", { method: "POST", body: "{}" }),
  changePassword: (old_password: string, new_password: string) =>
    req<{ ok: boolean }>("/api/auth/change-password", {
      method: "POST", body: JSON.stringify({ old_password, new_password }),
    }),
  folders: (accountId?: string) =>
    req<FolderInfo[]>(`/api/folders${accountId ? `?account_id=${accountId}` : ""}`),
  labels: (accountId?: string) =>
    req<LabelInfo[]>(`/api/labels${accountId ? `?account_id=${accountId}` : ""}`),
  emails: (p: { account_id?: string; folder?: string; label?: string; starred?: boolean; unread?: boolean; q?: string }) => {
    const s = new URLSearchParams();
    if (p.account_id) s.set("account_id", p.account_id);
    if (p.folder) s.set("folder", p.folder);
    if (p.label) s.set("label", p.label);
    if (p.starred) s.set("starred", "true");
    if (p.unread) s.set("unread", "true");
    if (p.q) s.set("q", p.q);
    return req<Email[]>(`/api/emails?${s}`);
  },
  compose: (body: { from_account_id?: string; to_addr: string; subject: string; body: string; draft: boolean }) =>
    req<Email>("/api/emails", { method: "POST", body: JSON.stringify(body) }),
  patch: (id: string, body: { is_read?: boolean; is_starred?: boolean; folder?: string }) =>
    req<Email>(`/api/emails/${id}`, { method: "PATCH", body: JSON.stringify(body) }),
  remove: (id: string) => req<void>(`/api/emails/${id}`, { method: "DELETE" }),
  domains: () => req<Domain[]>("/api/domains"),
  createDomain: (name: string) =>
    req<Domain>("/api/domains", { method: "POST", body: JSON.stringify({ name }) }),
  deleteDomain: (id: string) => req<void>(`/api/domains/${id}`, { method: "DELETE" }),
  verifyDomain: (id: string) =>
    req<VerifyItem[]>(`/api/domains/${id}/verify`, { method: "POST", body: "{}" }),
  accounts: () => req<Account[]>("/api/accounts"),
  createAccount: (body: { domain_id: string; local_part: string; password: string }) =>
    req<Account>("/api/accounts", { method: "POST", body: JSON.stringify(body) }),
  deleteAccount: (id: string) => req<void>(`/api/accounts/${id}`, { method: "DELETE" }),
  createExternalAccount: (body: CreateExternalReq) =>
    req<{ account: Account; sync: SyncResult | null; sync_error: string }>(
      "/api/accounts/external", { method: "POST", body: JSON.stringify(body) }),
  syncAccount: (id: string) =>
    req<SyncResult>(`/api/accounts/${id}/sync`, { method: "POST", body: "{}" }),
  oauthStatus: () => req<OAuthStatus>("/api/oauth/status"),
  oauthStart: (provider: string) =>
    req<{ url: string }>(`/api/oauth/${provider}/start`),
};
