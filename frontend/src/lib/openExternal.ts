import { api } from "@/lib/api";

/** 在系统默认浏览器中打开 http/https 链接。 */
export async function openExternal(url: string): Promise<boolean> {
  const u = (url ?? "").trim();
  if (!/^https?:\/\//i.test(u)) return false;
  try {
    await api.openUrl(u);
    return true;
  } catch {
    return false;
  }
}