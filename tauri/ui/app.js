"use strict";

const { invoke } = window.__TAURI__.core;
const { getCurrentWindow } = window.__TAURI__.window;
const { listen } = window.__TAURI__.event;
const appWindow = getCurrentWindow();

/* ---------------------------------------------------------------- constants */


const ROW_H = 32;
const OVERSCAN = 20;
const POLL_MS = 1000;
const ICON_BATCH = 50;
// The sidebar is fixed width; the value is still written to .env for compatibility.
const DEFAULT_SIDEBAR_WIDTH = 112;

// Current .env RM_SORT_COLUMN (format 2) column indices:
// 0 NAME, 1 EXECUTE, 2 PID, 3 STATUS, 4 USER, 5 ADMIN, 6 CPU, 7 MEMORY.
const COLUMNS = [
  { index: 0, key: "softwareName", label: "NAME", size: "minmax(120px, 1.5fr)", align: "name" },
  { index: 1, key: "name", label: "EXECUTE", size: "minmax(100px, 1fr)", align: "exec" },
  { index: 2, key: "pid", label: "PID", size: "56px", align: "right", tone: "dim" },
  { index: 3, key: "status", label: "STATUS", size: "124px", align: "center" },
  { index: 4, key: "username", label: "USER", size: "76px", align: "center", tone: "sec", secondary: true },
  { index: 5, key: "isAdmin", label: "ADMIN", size: "56px", align: "center", secondary: true },
  { index: 6, key: "cpuUsage", label: "CPU", size: "64px", align: "right" },
  { index: 7, key: "memoryBytes", label: "MEMORY", size: "80px", align: "right", tone: "sec" },
];


const GAUGE_COLORS = {
  cpu: "var(--cpu)",
  memory: "var(--mem)",
  disk: "var(--disk)",
  gpu: "var(--gpu)",
};

/* -------------------------------------------------------------------- state */

const state = {
  snapshot: null,
  search: "",
  selectedPid: null,
  sortSpecs: [],
  theme: "blue",
  sidebarWidth: DEFAULT_SIDEBAR_WIDTH,
  view: [],
  iconCache: new Map(), // exe path -> data URL | null
  pendingIcons: new Set(),
  inFlight: false,
};

const dom = {
  html: document.documentElement,
  gauges: document.getElementById("gauges"),
  thead: document.getElementById("thead"),
  scrollArea: document.getElementById("scrollArea"),
  virtual: document.getElementById("virtual"),
  rows: document.getElementById("rows"),
  empty: document.getElementById("emptyState"),
  countChip: document.getElementById("countChip"),
  footSummary: document.getElementById("footSummary"),
  searchInput: document.getElementById("searchInput"),
  searchClear: document.getElementById("searchClear"),
  table: document.querySelector(".table"),
  sidebar: document.querySelector(".sidebar"),
  themePicker: document.getElementById("themePicker"),
  menu: document.getElementById("contextMenu"),
  tooltip: document.getElementById("tooltip"),
  toast: document.getElementById("toast"),
  titlebar: document.getElementById("titlebar"),
  winMinimize: document.getElementById("winMinimize"),
  winMaximize: document.getElementById("winMaximize"),
  winClose: document.getElementById("winClose"),
};


/* ------------------------------------------------------------------ helpers */

function formatBytes(bytes) {
  const kb = bytes / 1024;
  const mb = kb / 1024;
  const gb = mb / 1024;
  if (gb >= 1) return `${gb.toFixed(1)} GB`;
  if (mb >= 1) return `${mb.toFixed(1)} MB`;
  if (kb >= 1) return `${kb.toFixed(1)} KB`;
  return `${Math.round(bytes)} B`;
}

function el(tag, className, text) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
}

let toastTimer = null;
function toast(message) {
  dom.toast.textContent = message;
  dom.toast.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => {
    dom.toast.hidden = true;
  }, 3000);
}

function runCommand(command, args) {
  return invoke(command, args).catch((error) => {
    toast(typeof error === "string" ? error : String(error));
    return null;
  });
}

/* ------------------------------------------------------------------ sorting */

const DEFAULT_DIRECTION = { 2: "desc", 6: "desc", 7: "desc" };

function compareColumn(column, a, b) {
  switch (column) {
    case 0:
      return (a.softwareName || a.name).localeCompare(b.softwareName || b.name, undefined, { numeric: true, sensitivity: "base" });
    case 1:
      return (a.name || "").localeCompare(b.name || "", undefined, { numeric: true, sensitivity: "base" });
    case 2:
      return a.pid - b.pid;
    case 3:
      return a.status.localeCompare(b.status);
    case 4:
      return (a.username || "").localeCompare(b.username || "");
    case 5:
      return Number(a.isAdmin) - Number(b.isAdmin);
    case 6:
      return a.cpuUsage - b.cpuUsage;
    case 7:
      return a.memoryBytes - b.memoryBytes;
    default:
      return 0;
  }
}

function sortProcesses(list) {
  if (!state.sortSpecs.length) return list;
  return list.sort((a, b) => {
    for (const spec of state.sortSpecs) {
      const delta = compareColumn(spec.column, a, b);
      if (delta !== 0) return spec.direction === "desc" ? -delta : delta;
    }
    return a.pid - b.pid;
  });
}

function applyDefaultSort() {
  const column = COLUMNS.find((entry) => entry.index === persistedSort.column) || COLUMNS[6];
  state.sortSpecs = [
    { column: column.index, direction: persistedSort.direction },
  ];
}

/* ------------------------------------------------------------------- search */

function matchesSearch(process, query) {
  if (!query) return true;
  const haystack = [
    process.softwareName,
    process.name,
    process.username,
    process.fullPath,
    process.status,
    String(process.pid),
  ]
    .join("\n")
    .toLowerCase();
  if (haystack.includes(query)) return true;
  if (process.isAdmin && ["admin", "isadmin", "yes", "root"].includes(query)) return true;
  return false;
}

/* -------------------------------------------------------------------- table */

function secondaryColumnsVisible() {
  // While the empty state is shown the scroll area is hidden (width 0), so fall
  // back to the table width minus the scrollbar gutter that would be reserved.
  const available = dom.scrollArea.clientWidth || Math.max(0, dom.table.clientWidth - 10);
  const fixed = 56 + 124 + 76 + 56 + 64 + 80;
  return available >= fixed + 8 * 12 + 220;
}

function activeColumns() {
  const showSecondary = secondaryColumnsVisible();
  return COLUMNS.filter((column) => !column.secondary || showSecondary);
}

let headerKey = "";

function renderHeader(force = false) {
  const columns = activeColumns();
  const key =
    columns.map((column) => column.index).join(",") +
    "|" +
    state.sortSpecs.map((spec) => `${spec.column}:${spec.direction}`).join(",");
  if (!force && key === headerKey) return;
  headerKey = key;

  dom.thead.style.setProperty("--cols", columns.map((column) => column.size).join(" "));
  dom.thead.replaceChildren(
    ...columns.map((column) => {
      const spec = state.sortSpecs.find((entry) => entry.column === column.index);
      const cell = el("div", "th");
      if (spec) cell.classList.add("sorted");
      cell.append(el("span", null, column.label));
      const caret = el("span", "caret", spec ? (spec.direction === "asc" ? "▲" : "▼") : "↕");
      cell.append(caret);

      cell.title = "Shift-click to add a secondary sort";
      cell.addEventListener("click", (event) => onHeaderClick(column.index, event.shiftKey));
      return cell;
    })
  );
}

function onHeaderClick(column, shift) {
  const existing = state.sortSpecs.findIndex((spec) => spec.column === column);

  if (shift) {
    if (existing >= 0) {
      state.sortSpecs[existing].direction =
        state.sortSpecs[existing].direction === "asc" ? "desc" : "asc";
    } else {
      state.sortSpecs.push({ column, direction: DEFAULT_DIRECTION[column] || "asc" });
    }
  } else if (existing === 0 && state.sortSpecs.length === 1) {
    state.sortSpecs[0].direction =
      state.sortSpecs[0].direction === "asc" ? "desc" : "asc";
  } else {
    state.sortSpecs = [{ column, direction: DEFAULT_DIRECTION[column] || "asc" }];
  }

  renderHeader(true);
  render();
  persistSort();
}

/* --------------------------------------------------------------- icon badge */

function badgeStyle(process) {
  let hash = 2166136261;
  const label = process.softwareName || process.name;
  for (let i = 0; i < label.length; i += 1) {
    hash ^= label.charCodeAt(i);
    hash = Math.imul(hash, 16777619);
  }
  hash ^= process.pid;
  const hue = ((hash % 360) + 360) % 360;
  const lightness = getComputedStyle(dom.html).getPropertyValue("--badge-light").trim() || "68%";
  // Muted on purpose: the badge must not out-shout the process name.
  return `background: hsl(${hue} 30% ${lightness})`;
}


function badgeChar(name) {
  for (const char of name) {
    if (/[0-9A-Za-z\u4e00-\u9fff\u3040-\u30ff\uac00-\ud7af]/.test(char)) return char.toUpperCase();
  }
  return "?";
}

/* ------------------------------------------------------------------- rows */

function visibleSlice() {
  const scrollTop = dom.scrollArea.scrollTop;
  const height = dom.scrollArea.clientHeight || 400;
  const start = Math.max(0, Math.floor(scrollTop / ROW_H) - OVERSCAN);
  const end = Math.min(state.view.length, Math.ceil((scrollTop + height) / ROW_H) + OVERSCAN);
  return { start, end };
}

/// Rebuilds the cells of an existing row node, so the row element itself stays
/// stable across 1s polls (keeps hover, click and double-click reliable).
function fillRow(row, process, columns) {
  row._process = process;
  row.dataset.pid = String(process.pid);
  row.classList.toggle("selected", process.pid === state.selectedPid);
  row.style.setProperty("--cols", columns.map((column) => column.size).join(" "));

  const fragment = document.createDocumentFragment();
  for (const column of columns) {
    if (column.index === 0) {
      const cell = el("div", "cell name");
      const icon = state.iconCache.get(process.fullPath);
      if (icon) {
        const image = el("img", "picon");
        image.src = icon;
        image.alt = "";
        cell.append(image);
      } else if (icon === undefined) {
        const badge = el("div", "pbadge", badgeChar(process.softwareName || process.name));
        badge.setAttribute("style", badgeStyle(process));
        cell.append(badge);
        requestIcon(process.fullPath);
      } else {
        const badge = el("div", "pbadge", badgeChar(process.softwareName || process.name));
        badge.setAttribute("style", badgeStyle(process));
        cell.append(badge);
      }
      cell.append(el("span", "pname", process.softwareName || process.name));
      if (process.hasWindow) {
        const dot = el("span", "dot");
        dot.title = "Has a window — double-click to bring it to front";
        cell.append(dot);
      }
      fragment.append(cell);
      continue;
    }

    if (column.index === 3) {
      const cell = el("div", "cell center");
      const pill = el("span", "pill " + process.statusKind, process.status);
      cell.append(pill);
      fragment.append(cell);
      continue;
    }

    if (column.index === 5) {
      const cell = el("div", "cell center" + (process.isAdmin ? " admin-yes" : " sec"));
      cell.textContent = process.isAdmin ? "Yes" : "No";
      fragment.append(cell);
      continue;
    }

    if (column.index === 6) {
      const cell = el("div", "cell right");
      if (!process.cpuValid) {
        cell.classList.add("dim");
        cell.textContent = "-";
      } else {
        const value = process.cpuUsage;
        cell.textContent = `${value.toFixed(1)}%`;
        if (value >= 60) cell.classList.add("cpu-high");
        else if (value >= 25) cell.classList.add("cpu-mid");
      }
      fragment.append(cell);
      continue;
    }

    const cell = el("div", `cell ${column.align}` + (column.tone ? " " + column.tone : ""));
    if (column.index === 7) {
      cell.textContent = formatBytes(process.memoryBytes);
    } else {
      const value = process[column.key];
      cell.textContent = value === undefined || value === null || value === "" ? "—" : String(value);
    }
    fragment.append(cell);
  }
  row.replaceChildren(fragment);
}

function createRow(process, columns) {
  const row = el("div", "row");
  fillRow(row, process, columns);

  row.addEventListener("click", () => {
    const current = row._process;
    if (current) selectRow(current.pid, row);
  });
  row.addEventListener("dblclick", () => {
    const current = row._process;
    if (current && current.hasWindow) runCommand("bring_to_front", { pid: current.pid });
  });
  row.addEventListener("contextmenu", (event) => {
    const current = row._process;
    if (!current) return;
    event.preventDefault();
    selectRow(current.pid, row);
    openMenu(event.clientX, event.clientY, current);
  });

  return row;
}

function selectRow(pid, row) {
  state.selectedPid = pid;
  for (const sibling of dom.rows.children) {
    sibling.classList.toggle("selected", sibling === row);
  }
}

const renderedRows = { key: "", rows: [] };

function renderRows() {
  const columns = activeColumns();
  const { start, end } = visibleSlice();
  const slice = state.view.slice(start, end);
  // Rows are only rebuilt when the visible PID sequence or the column set
  // changes (sort, search, scroll, resize). A plain refresh updates them in place.
  const key =
    columns.map((column) => column.index).join(",") +
    "|" +
    slice.map((process) => process.pid).join(",");

  if (key !== renderedRows.key || renderedRows.rows.length !== slice.length) {
    const fragment = document.createDocumentFragment();
    renderedRows.rows = slice.map((process) => {
      const row = createRow(process, columns);
      fragment.append(row);
      return row;
    });
    dom.rows.replaceChildren(fragment);
    renderedRows.key = key;
  } else {
    slice.forEach((process, index) => fillRow(renderedRows.rows[index], process, columns));
  }

  dom.rows.style.transform = `translateY(${start * ROW_H}px)`;
  dom.virtual.style.height = `${state.view.length * ROW_H}px`;

  const isEmpty = state.view.length === 0;
  dom.empty.hidden = !isEmpty;
  dom.scrollArea.hidden = isEmpty;
}

/* ----------------------------------------------------------------- gauges */

const RING_RADIUS = 38;
const RING_CIRCUMFERENCE = 2 * Math.PI * RING_RADIUS;

const gaugeNodes = { key: "", nodes: [] };

function createGaugeNode(label, color) {
  const cell = el("div", "gauge");
  const wrap = el("div", "ring");

  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.setAttribute("viewBox", "0 0 84 84");

  const track = document.createElementNS("http://www.w3.org/2000/svg", "circle");
  track.setAttribute("class", "track");
  track.setAttribute("cx", "42");
  track.setAttribute("cy", "42");
  track.setAttribute("r", String(RING_RADIUS));

  const arc = document.createElementNS("http://www.w3.org/2000/svg", "circle");
  arc.setAttribute("class", "arc");
  arc.setAttribute("cx", "42");
  arc.setAttribute("cy", "42");
  arc.setAttribute("r", String(RING_RADIUS));
  arc.setAttribute("stroke", color);

  svg.append(track, arc);

  const inner = el("div", "ring-inner");
  const value = el("div", "ring-value");
  inner.append(value, el("div", "ring-label", label));
  wrap.append(svg, inner);
  cell.append(wrap);

  const node = { cell, arc, value, detail: "" };
  cell.addEventListener("mouseenter", () => showTooltip(cell, node.detail));
  cell.addEventListener("mouseleave", hideTooltip);
  return node;
}

function updateGaugeNode(node, percentage, detail, available) {
  const shown = available && percentage > 0.5;
  node.arc.style.display = shown ? "" : "none";
  if (shown) {
    const filled = (Math.min(percentage, 100) / 100) * RING_CIRCUMFERENCE;
    node.arc.setAttribute(
      "stroke-dasharray",
      `${filled.toFixed(2)} ${RING_CIRCUMFERENCE.toFixed(2)}`
    );
  }
  node.value.textContent = available ? `${Math.round(percentage)}%` : "N/A";
  node.detail = detail;
}

function gaugeEntries(system) {
  const entries = [
    {
      label: "CPU",
      color: GAUGE_COLORS.cpu,
      value: system.cpuUsage,
      detail: system.cpuName,
      available: true,
    },
    {
      label: "Memory",
      color: GAUGE_COLORS.memory,
      value: system.memoryUsage,
      detail: `${formatBytes(system.memoryUsed)} / ${formatBytes(system.memoryTotal)}`,
      available: true,
    },
  ];

  for (const disk of system.disks) {
    entries.push({
      label: `Disk ${disk.name}`,
      color: GAUGE_COLORS.disk,
      value: disk.usagePercentage,
      detail: `${formatBytes(disk.totalBytes - disk.freeBytes)} of ${formatBytes(disk.totalBytes)}`,
      available: true,
    });
  }

  let gpuDetail = system.gpuName;
  if (system.gpuMemory > 0) gpuDetail += `  ${formatBytes(system.gpuMemory)} VRAM`;
  entries.push({
    label: "GPU",
    color: GAUGE_COLORS.gpu,
    value: system.gpuUsage,
    detail: gpuDetail,
    available: system.gpuAvailable,
  });

  return entries;
}

function renderGauges() {
  const system = state.snapshot && state.snapshot.system;
  if (!system) return;

  const entries = gaugeEntries(system);
  const key = entries.map((entry) => entry.label).join("|");

  // Nodes are reused so a hovered gauge keeps its tooltip across refreshes.
  if (key !== gaugeNodes.key) {
    gaugeNodes.key = key;
    gaugeNodes.nodes = entries.map((entry) => createGaugeNode(entry.label, entry.color));
    dom.gauges.replaceChildren(...gaugeNodes.nodes.map((node) => node.cell));
  }

  entries.forEach((entry, index) => {
    updateGaugeNode(gaugeNodes.nodes[index], entry.value, entry.detail, entry.available);
  });
}

function showTooltip(anchor, text) {
  if (!text) return;

  dom.tooltip.textContent = text;
  dom.tooltip.hidden = false;

  const anchorRect = anchor.getBoundingClientRect();
  const tip = dom.tooltip.getBoundingClientRect();

  let left = anchorRect.left + anchorRect.width / 2 - tip.width / 2;
  left = Math.max(8, Math.min(left, window.innerWidth - tip.width - 8));

  let top = anchorRect.bottom + 8;
  if (top + tip.height > window.innerHeight - 8) {
    top = anchorRect.top - tip.height - 8;
  }

  dom.tooltip.style.left = `${left}px`;
  dom.tooltip.style.top = `${top}px`;
}

function hideTooltip() {
  dom.tooltip.hidden = true;
}


/* ------------------------------------------------------------- lazy icons */

let iconTimer = null;
let iconsFlushing = false;
function requestIcon(path) {
  if (!path || state.iconCache.has(path) || state.pendingIcons.has(path)) return;
  state.pendingIcons.add(path);
  clearTimeout(iconTimer);
  iconTimer = setTimeout(flushIcons, 150);
}

async function flushIcons() {
  if (iconsFlushing) return;
  iconsFlushing = true;
  try {
    while (state.pendingIcons.size) {
      const batch = Array.from(state.pendingIcons).slice(0, ICON_BATCH);
      await Promise.all(
        batch.map(async (path) => {
          let url = null;
          try {
            url = await invoke("get_process_icon", { path });
          } catch (error) {
            url = null;
          }
          state.iconCache.set(path, url || null);
          state.pendingIcons.delete(path);
        })
      );
    }
  } finally {
    iconsFlushing = false;
  }
  renderRows();
}

/* ------------------------------------------------------------- main render */

function render() {
  if (!state.snapshot) return;
  const query = state.search.trim().toLowerCase();
  const all = state.snapshot.processes;

  state.view = sortProcesses(all.filter((process) => matchesSearch(process, query)));

  renderGauges();
  renderHeader();

  dom.countChip.textContent = String(state.view.length);
  dom.footSummary.textContent = query
    ? `${state.view.length} of ${all.length} processes`
    : `${state.view.length} processes`;

  renderRows();
}

async function poll() {
  if (state.inFlight) return;
  state.inFlight = true;
  try {
    state.snapshot = await invoke("get_snapshot");
    render();
  } catch (error) {
    // Keep the previous frame; the backend recovers on the next tick.
    console.error(error);
  } finally {
    state.inFlight = false;
  }
}

/* ----------------------------------------------------------- context menu */

function openMenu(x, y, process) {
  dom.menu.replaceChildren();

  const item = (label, handler, options = {}) => {
    const button = el("button", options.className, label);
    if (options.disabled) button.disabled = true;
    else button.addEventListener("click", () => {
      closeMenu();
      handler();
    });
    dom.menu.append(button);
  };

  if (process.hasWindow) {
    item("Bring to Front", () => runCommand("bring_to_front", { pid: process.pid }));
  }
  item(
    "Open File Location",
    () => runCommand("open_file_location", { path: process.fullPath }),
    { disabled: !process.fullPath }
  );
  dom.menu.append(el("div", "sep"));
  item("Kill Process", () => runCommand("kill_process", { pid: process.pid }), {
    className: "danger",
    disabled: process.pid <= 1,
  });

  dom.menu.hidden = false;
  const rect = dom.menu.getBoundingClientRect();
  dom.menu.style.left = `${Math.max(8, Math.min(x, window.innerWidth - rect.width - 8))}px`;
  dom.menu.style.top = `${Math.max(8, Math.min(y, window.innerHeight - rect.height - 8))}px`;
}

function closeMenu() {
  dom.menu.hidden = true;
}

document.addEventListener("mousedown", (event) => {
  if (!dom.menu.hidden && !dom.menu.contains(event.target)) closeMenu();
});
document.addEventListener("keydown", (event) => {
  if (event.key === "Escape") closeMenu();
});
window.addEventListener("blur", closeMenu);
dom.scrollArea.addEventListener("scroll", () => {
  closeMenu();
  renderRows();
});
window.addEventListener("resize", () => {
  closeMenu();
  render();
});

/* -------------------------------------------------------------- search ui */

dom.searchInput.addEventListener("input", () => {
  state.search = dom.searchInput.value;
  dom.searchClear.hidden = state.search.length === 0;
  dom.scrollArea.scrollTop = 0;
  render();
});

dom.searchClear.addEventListener("click", () => {
  dom.searchInput.value = "";
  state.search = "";
  dom.searchClear.hidden = true;
  dom.searchInput.focus();
  render();
});

/* -------------------------------------------------------------- theme ui */

function setTheme(theme, persist = true) {
  state.theme = theme;
  dom.html.dataset.theme = theme;
  for (const button of dom.themePicker.querySelectorAll(".swatch")) {
    const current = button.dataset.themeChoice === theme;
    button.classList.toggle("active", current);
    button.setAttribute("aria-pressed", String(current));
  }
  if (persist) saveSettings();
  if (state.snapshot) render();
}

function openThemePicker() {
  dom.themePicker.classList.add("open");
}

function closeThemePicker() {
  dom.themePicker.classList.remove("open");
}

dom.themePicker.addEventListener("click", (event) => {
  const button = event.target.closest(".swatch");
  if (!button) return;

  // Collapsed: the single circle opens the cluster. Expanded: pick a theme.
  if (!dom.themePicker.classList.contains("open")) {
    openThemePicker();
    return;
  }

  setTheme(button.dataset.themeChoice);
  closeThemePicker();
});

document.addEventListener("mousedown", (event) => {
  if (!dom.themePicker.contains(event.target)) closeThemePicker();
});


/* ---------------------------------------------------------------- settings */

let persistedSort = { column: 6, direction: "desc" };

function currentSettings() {
  const primary = state.sortSpecs[0] || { column: 6, direction: "desc" };
  return {
    theme: state.theme,
    // The Tauri UI has a fixed compact sidebar, but it keeps the value written
    // by the legacy build so switching between the two apps does not reset it.
    sidebarWidth: state.sidebarWidth,

    sortColumn: primary.column,
    sortDescending: primary.direction === "desc",
  };
}

function saveSettings() {
  invoke("save_settings", { settings: currentSettings() }).catch(() => {});
}

function persistSort() {
  const primary = state.sortSpecs[0];
  if (primary) {
    persistedSort = { column: primary.column, direction: primary.direction };
  }
  saveSettings();
}

/* --------------------------------------------------------- window controls */

async function syncMaximized() {
  try {
    const maximized = await appWindow.isMaximized();
    dom.winMaximize.classList.toggle("maximized", maximized);
    dom.winMaximize.title = maximized ? "Restore" : "Maximize";
  } catch (error) {
    // The window API is unavailable in a plain browser preview.
  }
}

function setupWindowControls() {
  dom.winMinimize.addEventListener("click", () => appWindow.minimize().catch(() => {}));
  dom.winMaximize.addEventListener("click", () => {
    appWindow
      .toggleMaximize()
      .then(syncMaximized)
      .catch(() => {});
  });
  dom.winClose.addEventListener("click", () => appWindow.close().catch(() => {}));

  // Double-clicking the empty part of the title bar toggles maximize, like the
  // system title bar it replaces.
  dom.titlebar.addEventListener("dblclick", (event) => {
    if (event.target.closest(".win-btn, .swatch")) return;
    appWindow
      .toggleMaximize()
      .then(syncMaximized)
      .catch(() => {});
  });

  if (typeof appWindow.onResized === "function") {
    appWindow.onResized(syncMaximized).catch(() => {});
  } else {
    listen("tauri://resize", syncMaximized).catch(() => {});
  }
  syncMaximized();
}

/* ------------------------------------------------------------------- boot */

async function boot() {
  setupWindowControls();

  let settings;
  try {
    settings = await invoke("get_settings");
  } catch (error) {
    settings = null;
  }


  if (settings) {
    state.theme = settings.theme || "blue";
    state.sidebarWidth = settings.sidebarWidth > 0 ? settings.sidebarWidth : DEFAULT_SIDEBAR_WIDTH;
    persistedSort = {
      column: settings.sortColumn ?? 6,
      direction: settings.sortDescending === false ? "asc" : "desc",
    };
  }


  setTheme(state.theme, false);
  applyDefaultSort();
  renderHeader();

  await poll();
  setInterval(poll, POLL_MS);
}

boot();
