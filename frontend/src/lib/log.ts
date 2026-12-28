/** 统一前端日志通道：插件与宿主都通过这里记录错误，不再用空 catch 静默吞掉。 */
export function logError(scope: string, error: unknown, context?: string): void {
  const detail = context ? ` ${context}` : "";
  console.error(`[ArtKit:${scope}]${detail}`, error);
}

export function logWarn(scope: string, message: string, context?: string): void {
  const detail = context ? ` ${context}` : "";
  console.warn(`[ArtKit:${scope}]${detail} ${message}`);
}