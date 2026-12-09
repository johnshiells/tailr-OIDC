<script lang="ts">
/// Shared tree node type used by FileBrowser and the recursive FileTreeNode.
/// Declared in a plain <script> block so it can be `export`ed (a <script setup>
/// block cannot export named types).
export interface TreeNode {
  name: string
  path: string
  isDir: boolean
  size?: number
  modified?: string
  children: TreeNode[]
  expanded: boolean
  loaded: boolean
  /** True while this directory's children are being fetched (inline spinner). */
  loading: boolean
  /** Direct children hidden because history toggle is off (empty-state hint). */
  hiddenHistorical?: number
}

/// Sidebar drag-resize bounds (px). Exported so App.vue clamps its persisted
/// width against the same limits. Keep in one place only — do not redeclare.
export const SIDEBAR_MIN_WIDTH = 180
export const SIDEBAR_MAX_WIDTH = 600
</script>

<script setup lang="ts">
import { ref, computed, watch, onMounted, onUnmounted } from 'vue'
import { useI18n } from 'vue-i18n'
import { listFiles } from '../services/api'
import type { FileEntry } from '../services/api'
import { useHistoricalFilter } from '../composables/useHistoricalFilter'
import { usePathDisplay } from '../composables/usePathDisplay'
import { useRecentFiles } from '../composables/useRecentFiles'
import { Search, ChevronDown, RefreshCw, Eye, EyeOff, FolderTree, Crosshair } from 'lucide-vue-next'
import FileTreeNode from './FileTreeNode.vue'
import { useToast } from '../composables/useToast'
import { useAuth } from '../composables/useAuth'

const { t } = useI18n()
const { showHistorical, isHistoricalFile, toggle: toggleHistorical } = useHistoricalFilter()
const { showFullPath, toggle: toggleFullPath } = usePathDisplay()
const { recentFiles, remove: removeRecent } = useRecentFiles()
const { warning: toastWarning } = useToast()
const { collectorMode, refreshAuthStatus } = useAuth()

const LAST_PATH_KEY = 'tailr-last-browser-path'

const recentCollapsed = ref(recentFiles.value.length === 0)
const jumpText = ref('')
const jumpBusy = ref(false)

function formatRelativeTime(ts: number): string {
  const diff = Date.now() - ts
  const min = Math.floor(diff / 60000)
  if (min < 1) return t('fileBrowser.justNow')
  if (min < 60) return `${min} ${t('fileBrowser.minAgo')}`
  const hr = Math.floor(min / 60)
  if (hr < 24) return `${hr} ${t('fileBrowser.hourAgo')}`
  const days = Math.floor(hr / 24)
  if (days === 1) return t('fileBrowser.yesterday')
  if (days < 7) return `${days} ${t('fileBrowser.daysAgo')}`
  return new Date(ts).toLocaleDateString(undefined, { month: 'short', day: 'numeric' })
}

function basename(path: string): string {
  const parts = path.split('/')
  return parts[parts.length - 1] || path
}

const emit = defineEmits<{
  select: [path: string]
  resize: [width: number]
}>()

const props = defineProps<{
  selectedFile: string | null
  width?: number
  refreshKey?: number
}>()

watch(() => props.refreshKey, (newVal, oldVal) => {
  if (newVal !== undefined && oldVal !== undefined && newVal !== oldVal) {
    refresh()
  }
})

const MIN_WIDTH = SIDEBAR_MIN_WIDTH
const MAX_WIDTH = SIDEBAR_MAX_WIDTH

const tree = ref<TreeNode[]>([])
const loading = ref(false)
const filterText = ref('')
const isDragging = ref(false)
const dragStartX = ref(0)
const dragStartWidth = ref(0)

/// Recursively drop historical (logrotate / .gz) files unless the toggle is on.
/// Must walk the whole depth so a rotated file nested several levels down is
/// still hidden — the old single-level filter missed those.
function applyHistoricalFilter(node: TreeNode): TreeNode | null {
  if (!node.isDir) {
    if (!showHistorical.value && isHistoricalFile(node.name)) return null
    return node
  }
  let hiddenHistorical = 0
  const children: TreeNode[] = []
  for (const c of node.children) {
    const mapped = applyHistoricalFilter(c)
    if (mapped) {
      children.push(mapped)
    } else if (!c.isDir && isHistoricalFile(c.name)) {
      hiddenHistorical++
    }
  }
  return { ...node, children, hiddenHistorical }
}

/// Recursively filter the tree by search query. A dir survives if it matches
/// or any descendant matches; matching dirs are forced expanded.
/// Always match against path (so typing an IP keeps the host folder and its
/// files), not only when the query contains `/`.
function applySearchFilter(node: TreeNode, q: string): TreeNode | null {
  const selfMatch =
    node.name.toLowerCase().includes(q) ||
    node.path.toLowerCase().includes(q)
  if (!node.isDir) return selfMatch ? node : null
  const children = node.children
    .map((c) => applySearchFilter(c, q))
    .filter((n): n is TreeNode => n !== null)
  if (selfMatch || children.length > 0) {
    // Dir name/path match (e.g. host IP): keep full children so the folder
    // isn't emptied by a query that only matches the directory.
    const keepChildren = selfMatch ? node.children : children
    return { ...node, children: keepChildren, expanded: true }
  }
  return null
}

const filteredTree = computed(() => {
  const q = filterText.value.trim().toLowerCase()
  // Historical filter first (depth-aware), then search.
  let base = tree.value
  if (!showHistorical.value) {
    base = base.map(applyHistoricalFilter).filter((n): n is TreeNode => n !== null)
  }
  if (!q) return base
  return base
    .map((n) => applySearchFilter(n, q))
    .filter((n): n is TreeNode => n !== null)
})

const filteredRecentFiles = computed(() => {
  const q = filterText.value.trim().toLowerCase()
  if (!q) return recentFiles.value
  return recentFiles.value.filter(
    (rf) =>
      basename(rf.path).toLowerCase().includes(q) ||
      (q.includes('/') && rf.path.toLowerCase().includes(q))
  )
})

function entriesToTree(entries: FileEntry[]): TreeNode[] {
  return [...entries]
    .sort((a, b) => {
      if (a.isDir !== b.isDir) return a.isDir ? -1 : 1
      const aHist = isHistoricalFile(a.name)
      const bHist = isHistoricalFile(b.name)
      if (aHist !== bHist) return aHist ? 1 : -1
      if (aHist && bHist) {
        const am = a.modified || ''
        const bm = b.modified || ''
        if (am !== bm) return bm.localeCompare(am)
      }
      return a.name.localeCompare(b.name, undefined, { numeric: true, sensitivity: 'base' })
    })
    .map((e) => entryToNode(e))
}

/// Convert a backend FileEntry to a TreeNode. Directories that already carry
/// children (from a recursive `?depth=N` listing) are marked loaded so the
/// pre-fetched subtree is available instantly on expand — but they start
/// collapsed. Preload is about speed, not flooding the view: 3 levels of data
/// are fetched, yet the user still expands directories on demand.
/// Empty-child directories stay unloaded for lazy expansion.
function entryToNode(e: FileEntry): TreeNode {
  const hasChildren = !!e.isDir && !!e.children && e.children.length > 0
  return {
    name: e.name,
    path: e.path,
    isDir: e.isDir,
    size: e.size,
    modified: e.modified,
    // Pre-fetched children → already loaded; otherwise lazy (load on expand).
    children: hasChildren ? e.children!.map(entryToNode) : [],
    // Collapsed by default — preload gives instant expand, not auto-expansion.
    expanded: false,
    loaded: hasChildren,
    loading: false,
  }
}

/**
 * Find the original TreeNode in `tree.value` by path.
 *
 * `filteredTree` creates shallow copies (`{ ...node }`) for rendering.
 * Those copies must NEVER be mutated — `toggleDir` / `loadChildren` would
 * write to the copy, bypassing the computed filter and leaking unfiltered
 * children into the view on the next re-render. Always look up the original.
 */
function findOriginalNode(path: string): TreeNode | null {
  function search(nodes: TreeNode[]): TreeNode | null {
    for (const n of nodes) {
      if (n.path === path) return n
      if (n.isDir) {
        const found = search(n.children)
        if (found) return found
      }
    }
    return null
  }
  return search(tree.value)
}

/// Flat listing depth for root and lazy expand. Large syslog trees (hundreds of
/// host folders under one root) must not prefetch depth>1 or the API stalls /
/// returns empty. Expand loads children on demand.
const LIST_DEPTH = 1

async function loadChildren(node: TreeNode): Promise<void> {
  if (node.loaded) return
  node.loading = true
  try {
    const entries = await listFiles(node.path, LIST_DEPTH)
    node.children = entriesToTree(entries)
    node.loaded = true
  } catch (e) {
    console.error('Failed to load directory:', e)
  } finally {
    node.loading = false
  }
}

async function toggleDir(node: TreeNode): Promise<void> {
  if (!node.isDir) return
  if (!node.loaded) {
    await loadChildren(node)
  }
  node.expanded = !node.expanded
  if (collectorMode.value && node.expanded) {
    rememberPath(node.path)
  }
}

function rememberPath(path: string): void {
  try {
    localStorage.setItem(LAST_PATH_KEY, path)
  } catch { /* ignore */ }
}

function loadRememberedPath(): string | null {
  try {
    return localStorage.getItem(LAST_PATH_KEY)
  } catch {
    return null
  }
}

/** Find a directory by exact name, else unique basename match, else path contains. */
function findHostDir(nodes: TreeNode[], query: string): TreeNode | null {
  const q = query.trim().toLowerCase()
  if (!q) return null
  let exact: TreeNode | null = null
  let nameHit: TreeNode | null = null
  let pathHit: TreeNode | null = null
  let nameHits = 0
  function walk(list: TreeNode[]): void {
    for (const n of list) {
      if (!n.isDir) continue
      const name = n.name.toLowerCase()
      const path = n.path.toLowerCase()
      if (name === q) exact = n
      if (name.includes(q)) {
        nameHits++
        if (!nameHit) nameHit = n
      }
      if (!pathHit && path.includes(q)) pathHit = n
      if (n.children.length) walk(n.children)
    }
  }
  walk(nodes)
  if (exact) return exact
  if (nameHits === 1) return nameHit
  return pathHit
}

async function jumpToHost(): Promise<void> {
  if (!collectorMode.value) return
  const q = jumpText.value.trim()
  if (!q || jumpBusy.value) return
  jumpBusy.value = true
  try {
    // Prefer filter box for browse; jump expands without replacing the filter.
    const target = findHostDir(tree.value, q)
    if (!target) {
      toastWarning(t('fileBrowser.jumpHostMissing'))
      return
    }
    await ensureVisible(target.path.endsWith('/') ? target.path : target.path + '/')
    const original = findOriginalNode(target.path)
    if (original) {
      if (!original.loaded) await loadChildren(original)
      original.expanded = true
      rememberPath(original.path)
    }
    // Sync filter so the host stays visible among ~800 peers.
    if (!filterText.value.trim()) {
      filterText.value = q
    }
  } finally {
    jumpBusy.value = false
  }
}

/// Handle a directory toggle emitted from FileTreeNode. The emitted node may be
/// a shallow copy from `filteredTree`; always operate on the original in `tree`
/// so mutations (expand/loaded/children) persist and don't leak past the filter.
function onNodeToggle(node: TreeNode): void {
  if (!node.isDir) return
  const original = findOriginalNode(node.path)
  if (original) {
    toggleDir(original)
  }
}

async function refresh(): Promise<void> {
  loading.value = true
  try {
    const entries = await listFiles(undefined, LIST_DEPTH)
    tree.value = entriesToTree(entries)
  } catch (e) {
    console.error('Failed to load files:', e)
  } finally {
    loading.value = false
  }
}

async function restoreRememberedPath(): Promise<void> {
  if (!collectorMode.value) return
  const last = loadRememberedPath()
  if (!last) return
  try {
    await ensureVisible(last.endsWith('/') ? last : last + '/')
    const original = findOriginalNode(last)
    if (original?.isDir) {
      if (!original.loaded) await loadChildren(original)
      original.expanded = true
    }
  } catch {
    /* path may no longer exist */
  }
}

function onDragStart(event: MouseEvent): void {
  isDragging.value = true
  dragStartX.value = event.clientX
  dragStartWidth.value = props.width ?? 220
  document.addEventListener('mousemove', onDragMove)
  document.addEventListener('mouseup', onDragEnd)
  document.body.style.cursor = 'col-resize'
  document.body.style.userSelect = 'none'
}

function onDragMove(event: MouseEvent): void {
  if (!isDragging.value) return
  const delta = event.clientX - dragStartX.value
  const newWidth = Math.max(MIN_WIDTH, Math.min(MAX_WIDTH, dragStartWidth.value + delta))
  emit('resize', newWidth)
}

function onDragEnd(): void {
  isDragging.value = false
  document.removeEventListener('mousemove', onDragMove)
  document.removeEventListener('mouseup', onDragEnd)
  document.body.style.cursor = ''
  document.body.style.userSelect = ''
}

onUnmounted(() => {
  document.removeEventListener('mousemove', onDragMove)
  document.removeEventListener('mouseup', onDragEnd)
})

/** Ensure the given file path is visible in the tree: expand parent dirs as needed. */
async function ensureVisible(filePath: string): Promise<void> {
  await expandToPath(tree.value, filePath)
}

/** Recursively expand directories along the path to filePath. */
async function expandToPath(nodes: TreeNode[], filePath: string): Promise<void> {
  const normalized = filePath.replace(/\/+$/, '')
  for (const node of nodes) {
    if (!node.isDir) continue
    if (node.path === normalized || filePath.startsWith(node.path + '/')) {
      if (!node.loaded) await loadChildren(node)
      if (!node.expanded) node.expanded = true
      if (node.path !== normalized) {
        await expandToPath(node.children, filePath)
      }
      return
    }
  }
}

defineExpose({ ensureVisible })

onMounted(async () => {
  // Ensure collector_mode is known before restore/jump (status is public).
  await refreshAuthStatus()
  await refresh()
  await restoreRememberedPath()
})
</script>

<template>
  <div class="file-browser">
    <div class="sidebar-header">
      <div class="filter-wrap">
        <Search class="filter-icon" :size="14" :stroke-width="2" />
        <input
          v-model="filterText"
          type="text"
          :placeholder="t('fileBrowser.filterFiles')"
          class="filter-input"
        />
        <button v-if="filterText" class="filter-clear" @click="filterText = ''">✕</button>
      </div>
      <div v-if="collectorMode" class="jump-wrap" :title="t('fileBrowser.jumpHost')">
        <input
          v-model="jumpText"
          type="text"
          :placeholder="t('fileBrowser.jumpHostPlaceholder')"
          class="jump-input"
          @keydown.enter.prevent="jumpToHost"
        />
        <button class="jump-btn" :disabled="jumpBusy" @click="jumpToHost" :title="t('fileBrowser.jumpHost')">
          <Crosshair :size="14" :stroke-width="2" />
        </button>
      </div>
    </div>
    <div class="nav-scroll">
      <div class="quick-access">
        <div class="nav-section">
          <div class="section-header" @click="recentCollapsed = !recentCollapsed">
            <span class="section-title">{{ t('fileBrowser.recent') }}</span>
            <div class="section-chevron" :class="{ collapsed: recentCollapsed }">
              <ChevronDown :size="14" :stroke-width="2.5" />
            </div>
          </div>
          <div v-show="!recentCollapsed || (filterText && filteredRecentFiles.length > 0)" class="section-body">
            <div
              v-for="rf in filteredRecentFiles"
              :key="rf.path"
              class="nav-item"
              :class="{ 'is-path-mode': showFullPath }"
              :title="rf.path"
              @click="emit('select', rf.path)"
            >
              <span class="nav-text">{{ showFullPath ? rf.path : basename(rf.path) }}</span>
              <span class="nav-time">{{ formatRelativeTime(rf.openedAt) }}</span>
              <button class="nav-remove" @click.stop="removeRecent(rf.path)">✕</button>
            </div>
          </div>
        </div>
      </div>

      <div class="nav-section files-section">
        <div class="section-header">
          <span class="section-title">{{ t('fileBrowser.files') }}</span>
          <div class="section-actions" @click.stop>
            <button
              class="section-icon-btn"
              :class="{ active: showFullPath }"
              @click="toggleFullPath"
              :title="showFullPath ? t('fileBrowser.hideFullPath') : t('fileBrowser.showFullPath')"
            >
              <FolderTree :size="16" :stroke-width="2" />
            </button>
            <button
              class="section-icon-btn"
              @click="toggleHistorical"
              :title="showHistorical ? t('fileBrowser.hideHistory') : t('fileBrowser.showHistory')"
            >
              <Eye v-if="showHistorical" :size="17" :stroke-width="2" />
              <EyeOff v-else :size="17" :stroke-width="2" />
            </button>
            <button class="section-icon-btn" @click="refresh" :title="t('fileBrowser.refresh')">
              <RefreshCw :size="14" :stroke-width="2" />
            </button>
          </div>
        </div>
        <div class="files-body">
          <div class="file-list" v-if="filteredTree.length > 0">
            <FileTreeNode
              v-for="node in filteredTree"
              :key="node.path"
              :node="node"
              :selected-file="props.selectedFile"
              :level="0"
              @select="emit('select', $event)"
              @toggle="onNodeToggle"
            />
          </div>
          <div v-else-if="loading" class="file-empty">{{ t('fileBrowser.loading') }}</div>
          <div v-else-if="filterText" class="file-empty">{{ t('fileBrowser.noMatchingFiles') }}</div>
          <div v-else class="file-empty">{{ t('fileBrowser.noFilesFound') }}</div>
        </div>
      </div>
    </div>
    <div
      class="resize-handle"
      :class="{ active: isDragging }"
      @mousedown.prevent="onDragStart"
    ></div>
  </div>
</template>

<style scoped>
.file-browser {
  display: flex;
  flex-direction: column;
  flex: 1;
  min-height: 0;
  overflow: hidden;
}

.sidebar-header {
  /* Global style.css sets height: var(--tabbar-h); two rows must override or the
     Host/IP field overflows onto Recent and steals clicks (toggles collapse). */
  height: auto;
  min-height: var(--tabbar-h);
  padding: 6px 8px;
  display: flex;
  flex-direction: column;
  align-items: stretch;
  gap: 6px;
  border-bottom: 1px solid var(--border);
  flex-shrink: 0;
  position: relative;
  z-index: 2;
  background: var(--bg-2);
  box-sizing: border-box;
}

.jump-wrap {
  display: flex;
  align-items: center;
  gap: 4px;
  flex-shrink: 0;
  position: relative;
  z-index: 1;
}

.jump-input {
  flex: 1;
  min-width: 0;
  height: 28px;
  border: 1px solid var(--border);
  border-radius: var(--radius-sm, 6px);
  background: var(--bg);
  font-family: var(--font-sans);
  font-size: 12px;
  color: var(--text);
  padding: 0 8px;
  outline: none;
}

.jump-input:focus {
  border-color: var(--accent, var(--border-2));
}

.jump-btn {
  width: 28px;
  height: 28px;
  border: 1px solid var(--border);
  border-radius: var(--radius-sm, 6px);
  background: transparent;
  color: var(--text-3);
  cursor: pointer;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 0;
  flex-shrink: 0;
}

.jump-btn:hover:not(:disabled) {
  background: var(--bg-3);
  color: var(--text);
}

.jump-btn:disabled {
  opacity: 0.5;
  cursor: default;
}

.filter-wrap {
  flex: 0 0 auto;
  width: 100%;
  min-width: 0;
  position: relative;
  display: flex;
  align-items: center;
}

.filter-icon {
  position: absolute;
  left: 8px;
  color: var(--text-3);
  pointer-events: none;
}

.filter-input {
  width: 100%;
  height: 36px;
  border: 1px solid var(--border);
  border-radius: var(--radius-sm, 6px);
  background: var(--bg);
  font-family: var(--font-sans);
  font-size: 12px;
  color: var(--text);
  padding: 0 26px 0 28px;
  outline: none;
  transition: border-color .15s ease;
}

.filter-input:focus {
  border-color: var(--accent, var(--border-2));
}

.filter-input::placeholder {
  color: var(--text-3);
}

.filter-clear {
  position: absolute;
  right: 4px;
  width: 20px;
  height: 20px;
  border: none;
  background: transparent;
  color: var(--text-3);
  cursor: pointer;
  display: flex;
  align-items: center;
  justify-content: center;
  font-size: 12px;
  padding: 0;
  border-radius: 4px;
}

.filter-clear:hover {
  background: var(--bg-3);
  color: var(--text);
}

.sidebar-actions {
  display: flex;
  gap: 4px;
  flex-shrink: 0;
}

/* ── Scroll container: quick-access card on top, Files tree fills the rest ── */
.nav-scroll {
  flex: 1;
  min-height: 0;
  overflow: hidden;
  display: flex;
  flex-direction: column;
  padding: 8px;
  gap: 8px;
}

.quick-access {
  flex-shrink: 0;
  max-height: 44%;
  overflow-y: auto;
  scrollbar-width: none;
}

.quick-access .nav-section {
  padding: 4px 0;
}

/* Files: the primary browse surface — no card, takes all remaining height */
.files-section {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  padding: 0;
}

.files-section .section-header {
  flex-shrink: 0;
  border-top: 1px solid var(--border);
}

.files-body {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  overflow: hidden;
}

.files-body .file-list {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  scrollbar-width: none;
}

.files-body .file-empty {
  flex: 1;
}

.nav-section {
  padding: 4px 0;
}

.section-header {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 6px 8px;
  cursor: pointer;
  user-select: none;
  transition: background .1s ease;
  height: 35px;
}

.section-chevron {
  width: 14px;
  height: 14px;
  display: flex;
  align-items: center;
  justify-content: center;
  color: var(--text-3);
  flex-shrink: 0;
  margin-left: auto;
  transition: transform .15s ease;
}

.section-chevron.collapsed {
  transform: rotate(-90deg);
}

.section-title {
  font-size: 14px;
  color: var(--text-3);
}

.section-actions {
  margin-left: auto;
  display: flex;
  gap: 4px;
}

.section-icon-btn {
  width: 24px;
  height: 24px;
  border: 1px solid transparent;
  border-radius: var(--radius-sm, 6px);
  background: transparent;
  color: var(--text-3);
  cursor: pointer;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 0;
  transition: background .12s ease, color .12s ease, border-color .12s ease;
}

.section-icon-btn:hover {
  background: var(--bg-3);
  color: var(--text);
}

.section-icon-btn.active {
  background: var(--accent-light, var(--bg-2));
  color: var(--accent);
  border-color: var(--accent);
}

.section-body {
  max-height: 160px;
  overflow-y: auto;
  scrollbar-width: none;
}

.nav-item {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 6px 8px;
  border-radius: var(--radius, 8px);
  cursor: pointer;
  transition: background .1s ease;
  user-select: none;
  position: relative;
  height: 40px;
}

.nav-item:hover {
  background: var(--bg-3);
}

.nav-item:hover .nav-remove {
  opacity: 1;
}

/* 互斥显示：默认 time 靠最右，hover 时让位给 remove 按钮 */
.nav-item:hover .nav-time {
  opacity: 0;
}

.nav-text {
  flex: 1;
  min-width: 0;
  font-size: 14px;
  color: var(--text);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

/* 全路径模式：与文件树行一致，路径换行最多 2 行 */
.nav-item.is-path-mode {
  height: auto;
  min-height: 40px;
}

.nav-item.is-path-mode .nav-text {
  font-size: 13px;
  line-height: 1.45;
  white-space: normal;
  word-break: break-all;
  display: -webkit-box;
  -webkit-box-orient: vertical;
  -webkit-line-clamp: 2;
}

.nav-time {
  font-size: 12px;
  color: var(--text-2);
  flex-shrink: 0;
  transition: opacity .15s ease;
}

.nav-remove {
  width: 20px;
  height: 20px;
  border: none;
  background: transparent;
  color: var(--text-3);
  cursor: pointer;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 0;
  border-radius: 4px;
  opacity: 0;
  transition: opacity .15s ease, color .12s ease, background .12s ease;
  flex-shrink: 0;
  font-size: 12px;
  line-height: 1;
  /* 脱离文档流，浮在 nav-item 最右端；与 nav-time 互斥切换 */
  position: absolute;
  right: 6px;
  top: 50%;
  transform: translateY(-50%);
}

.nav-remove:hover {
  background: var(--border-2);
  color: var(--text);
}

/* File rows / copy buttons / dir icons now live in FileTreeNode.vue (rendered
   recursively). Only the empty-state + container classes remain here. */

.file-empty {
  padding: 16px 12px;
  color: var(--text-3);
  font-size: 12px;
  text-align: center;
  flex: 1;
}

.resize-handle {
  position: absolute;
  top: 0;
  right: 0;
  width: 3px;
  height: 100%;
  cursor: col-resize;
  background: transparent;
  z-index: 10;
}

.resize-handle:hover,
.resize-handle.active {
  background: var(--accent);
  opacity: 0.5;
}

/* Hide scrollbar for all scrollable containers (Firefox + WebKit) */
.nav-scroll::-webkit-scrollbar,
.nav-quick-card::-webkit-scrollbar,
.quick-list::-webkit-scrollbar,
.bm-body::-webkit-scrollbar {
  display: none;
}
</style>