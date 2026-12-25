export function selectAvailableItem<T extends { id: string }>(
  filteredItems: T[],
  selectedId: string,
): T | null {
  return filteredItems.find((item) => item.id === selectedId)
    ?? filteredItems[0]
    ?? null;
}

export function completedSuccessfully(result: { phase: string } | null): boolean {
  return result?.phase === "completed";
}

export function shouldFinalizeSkippedCleanupLocally(
  nativeRuntime: boolean,
  jobId: string | null | undefined,
): boolean {
  return !nativeRuntime || !jobId;
}

export function toggleAllSelectableIds<T extends { id: string; is_critical?: boolean }>(
  items: T[],
  selectedIds: ReadonlySet<string>,
): Set<string> {
  const selectableIds = items.filter((item) => !item.is_critical).map((item) => item.id);
  const allSelected = selectableIds.length > 0
    && selectableIds.every((id) => selectedIds.has(id));
  return allSelected ? new Set() : new Set(selectableIds);
}

/**
 * 「全选推荐」只勾选扫描器能证明归属的高置信度且非关键项目。
 * 中低置信度残留必须由用户逐项确认，不能被「一键推荐」顺带选中。
 */
export function selectRecommendedIds<T extends { id: string; is_critical?: boolean; confidence?: string }>(
  items: T[],
): Set<string> {
  return new Set(
    items
      .filter((item) => !item.is_critical && item.confidence === "high")
      .map((item) => item.id),
  );
}
