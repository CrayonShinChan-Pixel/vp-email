export const API_BASE =
  process.env.NEXT_PUBLIC_API_BASE ?? "http://127.0.0.1:8787";

export interface Email {
  id: string;
  folder: string;
  from_name: string;
  from_addr: string;
  to_addr: string;
  subject: string;
  body: string;
  snippet: string;
  is_read: boolean;
  is_starred: boolean;
  labels: string[];
  created_at: string;
}
export interface FolderInfo { key: string; name: string; count: number; unread: number }
export interface LabelInfo { key: string; name: string; color: string; count: number }

async function req<T>(path: string, init?: RequestInit): Promise<T> {
  const r = await fetch(`${API_BASE}${path}`, {
    headers: { "Content-Type": "application/json" },
    ...init,
  });
  if (!r.ok) throw new Error(`${r.status} ${path}`);
  return (r.status === 204 ? undefined : await r.json()) as T;
}

export const api = {
  folders: () => req<FolderInfo[]>("/api/folders"),
  labels: () => req<LabelInfo[]>("/api/labels"),
  emails: (p: { folder?: string; label?: string; starred?: boolean; unread?: boolean; q?: string }) => {
    const s = new URLSearchParams();
    if (p.folder) s.set("folder", p.folder);
    if (p.label) s.set("label", p.label);
    if (p.starred) s.set("starred", "true");
    if (p.unread) s.set("unread", "true");
    if (p.q) s.set("q", p.q);
    return req<Email[]>(`/api/emails?${s}`);
  },
  compose: (body: { to_addr: string; subject: string; body: string; draft: boolean }) =>
    req<Email>("/api/emails", { method: "POST", body: JSON.stringify(body) }),
  patch: (id: string, body: { is_read?: boolean; is_starred?: boolean; folder?: string }) =>
    req<Email>(`/api/emails/${id}`, { method: "PATCH", body: JSON.stringify(body) }),
  remove: (id: string) => req<void>(`/api/emails/${id}`, { method: "DELETE" }),
};
