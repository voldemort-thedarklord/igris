import { html } from "@codemirror/lang-html";
import { css } from "@codemirror/lang-css";
import { javascript } from "@codemirror/lang-javascript";
import { json } from "@codemirror/lang-json";
import { markdown } from "@codemirror/lang-markdown";
import { python } from "@codemirror/lang-python";
import { rust } from "@codemirror/lang-rust";
import { cpp } from "@codemirror/lang-cpp";
import { java } from "@codemirror/lang-java";
import { go } from "@codemirror/lang-go";
import { vue } from "@codemirror/lang-vue";
import type { Extension } from "@codemirror/state";
import type { ProjectFileEntry } from "../../bindings/ProjectFileEntry";

export function languageExtensions(filePath: string): Extension[] {
  const lower = filePath.toLowerCase();
  if (lower.endsWith(".html") || lower.endsWith(".htm")) return [html()];
  if (lower.endsWith(".css") || lower.endsWith(".scss")) return [css()];
  if (lower.endsWith(".json")) return [json()];
  if (lower.endsWith(".md") || lower.endsWith(".markdown")) return [markdown()];
  if (lower.endsWith(".vue")) return [vue()];
  if (lower.endsWith(".py")) return [python()];
  if (lower.endsWith(".rs")) return [rust()];
  if (lower.endsWith(".go")) return [go()];
  if (lower.endsWith(".java")) return [java()];
  if (
    lower.endsWith(".cpp") ||
    lower.endsWith(".cc") ||
    lower.endsWith(".cxx") ||
    lower.endsWith(".hpp") ||
    lower.endsWith(".h") ||
    lower.endsWith(".c")
  ) {
    return [cpp()];
  }
  if (
    lower.endsWith(".js") ||
    lower.endsWith(".jsx") ||
    lower.endsWith(".mjs") ||
    lower.endsWith(".cjs") ||
    lower.endsWith(".ts") ||
    lower.endsWith(".tsx")
  ) {
    return [javascript({ jsx: true, typescript: lower.endsWith(".ts") || lower.endsWith(".tsx") })];
  }
  return [];
}

export interface FileTypeMeta {
  badge: string;
  colorClass: string;
  languageName: string;
}

export function getFileTypeMeta(filePath: string): FileTypeMeta {
  const lower = filePath.toLowerCase();
  if (lower.endsWith(".tsx") || lower.endsWith(".ts")) {
    return { badge: "TS", colorClass: "text-sky-400", languageName: "TypeScript" };
  }
  if (lower.endsWith(".jsx") || lower.endsWith(".js") || lower.endsWith(".mjs")) {
    return { badge: "JS", colorClass: "text-amber-300", languageName: "JavaScript" };
  }
  if (lower.endsWith(".vue")) {
    return { badge: "VUE", colorClass: "text-emerald-400", languageName: "Vue SFC" };
  }
  if (lower.endsWith(".html") || lower.endsWith(".htm")) {
    return { badge: "HTML", colorClass: "text-orange-400", languageName: "HTML" };
  }
  if (lower.endsWith(".css") || lower.endsWith(".scss")) {
    return { badge: "CSS", colorClass: "text-cyan-400", languageName: "CSS" };
  }
  if (lower.endsWith(".py")) {
    return { badge: "PY", colorClass: "text-yellow-300", languageName: "Python" };
  }
  if (lower.endsWith(".rs")) {
    return { badge: "RS", colorClass: "text-orange-300", languageName: "Rust" };
  }
  if (lower.endsWith(".go")) {
    return { badge: "GO", colorClass: "text-teal-300", languageName: "Go" };
  }
  if (lower.endsWith(".java")) {
    return { badge: "JV", colorClass: "text-rose-300", languageName: "Java" };
  }
  if (
    lower.endsWith(".cpp") ||
    lower.endsWith(".cc") ||
    lower.endsWith(".hpp") ||
    lower.endsWith(".h") ||
    lower.endsWith(".c")
  ) {
    return { badge: "C++", colorClass: "text-indigo-300", languageName: "C / C++" };
  }
  if (lower.endsWith(".json")) {
    return { badge: "{}", colorClass: "text-lime-300", languageName: "JSON" };
  }
  if (lower.endsWith(".toml")) {
    return { badge: "TOML", colorClass: "text-purple-300", languageName: "TOML" };
  }
  if (lower.endsWith(".md")) {
    return { badge: "MD", colorClass: "text-slate-300", languageName: "Markdown" };
  }
  return { badge: "TXT", colorClass: "text-muted", languageName: "Plain Text" };
}

export function getTemplateBadgeClass(templateId: string): string {
  switch (templateId) {
    case "react-vite":
    case "react-ts":
      return "border-sky-500/30 bg-sky-500/10 text-sky-300";
    case "nextjs":
      return "border-zinc-400/30 bg-zinc-400/10 text-zinc-200";
    case "vue-vite":
      return "border-emerald-500/30 bg-emerald-500/10 text-emerald-300";
    case "node-ts":
      return "border-lime-500/30 bg-lime-500/10 text-lime-300";
    case "python":
    case "python-fastapi":
      return "border-yellow-500/30 bg-yellow-500/10 text-yellow-200";
    case "rust":
      return "border-orange-500/30 bg-orange-500/10 text-orange-300";
    case "go":
      return "border-teal-500/30 bg-teal-500/10 text-teal-300";
    case "java":
      return "border-rose-500/30 bg-rose-500/10 text-rose-300";
    case "cpp":
      return "border-indigo-500/30 bg-indigo-500/10 text-indigo-300";
    default:
      return "border-amber-500/30 bg-amber-500/10 text-amber-300";
  }
}

export function guessTemplateLabelFromPrompt(raw: string): string {
  const lower = raw.toLowerCase();
  if (lower.includes("nextjs") || lower.includes("next.js") || lower.includes("next js")) {
    return "Next.js";
  }
  if (lower.includes("react") && (lower.includes("typescript") || /\btsx?\b/.test(lower))) {
    return "React + TS";
  }
  if (lower.includes("react") || lower.includes("vite") || /\bjsx\b/.test(lower)) {
    return "React + Vite";
  }
  if (/\bvue/.test(lower)) return "Vue 3";
  if (lower.includes("fastapi") || lower.includes("flask")) return "FastAPI";
  if (/\bpython\b|\bpy\b/.test(lower)) {
    return /\b(api|web|server|backend|rest)\b/.test(lower) ? "Python FastAPI" : "Python";
  }
  if (/\brust\b|\bcargo\b/.test(lower)) return "Rust";
  if (/\bgolang\b|\bgo\b/.test(lower)) return "Go";
  if (/\bjava\b/.test(lower)) return "Java";
  if (lower.includes("c++") || /\bcpp\b/.test(lower)) return "C++";
  if (/\bnode|express|typescript|\bts\b/.test(lower)) return "Node + TS";
  return "HTML / CSS / JS";
}

export interface FileTreeNode {
  name: string;
  path: string;
  isDir: boolean;
  size: number;
  children: FileTreeNode[];
}

export function buildFileTree(entries: ProjectFileEntry[]): FileTreeNode[] {
  const root: FileTreeNode[] = [];
  const dirMap = new Map<string, FileTreeNode>();

  const ensureDir = (dirPath: string): FileTreeNode => {
    const existing = dirMap.get(dirPath);
    if (existing) return existing;
    const parts = dirPath.split("/");
    const name = parts[parts.length - 1];
    const node: FileTreeNode = {
      name,
      path: dirPath,
      isDir: true,
      size: 0,
      children: [],
    };
    dirMap.set(dirPath, node);
    if (parts.length === 1) {
      root.push(node);
    } else {
      const parentPath = parts.slice(0, -1).join("/");
      ensureDir(parentPath).children.push(node);
    }
    return node;
  };

  for (const entry of entries) {
    if (entry.is_dir) {
      ensureDir(entry.path);
    }
  }

  for (const entry of entries) {
    if (entry.is_dir) continue;
    const parts = entry.path.split("/");
    const name = parts[parts.length - 1];
    const fileNode: FileTreeNode = {
      name,
      path: entry.path,
      isDir: false,
      size: entry.size,
      children: [],
    };
    if (parts.length === 1) {
      root.push(fileNode);
    } else {
      const parentPath = parts.slice(0, -1).join("/");
      ensureDir(parentPath).children.push(fileNode);
    }
  }

  const sortNodes = (nodes: FileTreeNode[]) => {
    nodes.sort((a, b) => {
      if (a.isDir !== b.isDir) return a.isDir ? -1 : 1;
      return a.name.localeCompare(b.name);
    });
    for (const n of nodes) {
      if (n.isDir) sortNodes(n.children);
    }
  };
  sortNodes(root);
  return root;
}
