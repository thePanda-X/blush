// A read-only look at the attached session's folder: a lazy tree, the most
// recently changed files (where screenshots show up), and a viewer.

import * as Dialog from "@radix-ui/react-dialog";
import { ArrowLeft, ChevronDown, ChevronRight, Download, ExternalLink, File, FileImage, Folder, RefreshCw, X } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { ago, bytes } from "../lib/format";
import { highlight, langOf } from "../lib/markdown";
import { cx, IconButton } from "./ui";

interface DirEntry {
  name: string;
  dir: boolean;
  size: number | null;
  mtime: number | null;
  skip: boolean;
}
interface RecentFile {
  path: string;
  mtime: number;
  size: number;
}
interface Picked {
  path: string;
  size: number | null;
  /** Busts the browser's cache when the same file is opened again. */
  at: number;
}

const IMAGE = /\.(png|jpe?g|gif|webp|bmp|ico|avif|svg)$/i;
const VIDEO = /\.(mp4|webm)$/i;
const BINARY = /\.(pdf|zip|gz|tgz|7z|rar|exe|dll|so|dylib|bin|o|a|lib|class|jar|wasm|woff2?|ttf|otf|mp3|wav|ogg|flac|mov|mkv|avi|psd|xlsx?|docx?|pptx?|sqlite|db)$/i;
const MAX_TEXT = 2 * 1024 * 1024;
const MAX_HIGHLIGHT = 192 * 1024;
const ICON_LINK = "inline-flex size-9 shrink-0 items-center justify-center rounded-md text-soft transition-colors hover:bg-hover hover:text-fg";

const q = (hostId: string, path: string, extra = "") =>
  `host=${encodeURIComponent(hostId)}&path=${encodeURIComponent(path)}${extra}`;
const rawUrl = (hostId: string, p: Picked, download = false) =>
  `/api/files/raw?${q(hostId, p.path, `&t=${p.at}${download ? "&download=1" : ""}`)}`;

async function getJson<T>(url: string): Promise<T> {
  const r = await fetch(url, { credentials: "same-origin", cache: "no-store" });
  const j = await r.json().catch(() => ({}));
  if (!r.ok) throw new Error(j.error ?? `The server said ${r.status}`);
  return j as T;
}

export function FilesDialog({ open, onOpenChange, hostId, rootLabel }: { open: boolean; onOpenChange: (o: boolean) => void; hostId: string; rootLabel: string }) {
  const [tab, setTab] = useState<"recent" | "tree">("recent");
  const [picked, setPicked] = useState<Picked | null>(null);
  const [nonce, setNonce] = useState(0);
  const pick = (path: string, size: number | null) => setPicked({ path, size, at: Date.now() });

  return (
    <Dialog.Root open={open} onOpenChange={onOpenChange}>
      <Dialog.Portal>
        <Dialog.Overlay className="overlay" />
        <Dialog.Content className="files-panel" aria-describedby={undefined} data-files>
          <header className="flex shrink-0 items-center gap-1 border-b border-line px-2 py-1.5" style={{ paddingTop: "max(0.375rem, env(safe-area-inset-top))" }}>
            <Dialog.Title className="min-w-0 flex-1 truncate px-2 font-medium text-fg">
              <span className="text-accent">◆</span> Files <span className="font-normal text-muted">· {rootLabel}</span>
            </Dialog.Title>
            <IconButton label="Refresh" onClick={() => { setNonce((n) => n + 1); if (picked) setPicked({ ...picked, at: Date.now() }); }} data-action="files-refresh">
              <RefreshCw size={15} />
            </IconButton>
            <Dialog.Close asChild>
              <IconButton label="Close">
                <X size={17} />
              </IconButton>
            </Dialog.Close>
          </header>
          <div className="flex min-h-0 flex-1">
            {/* Phones show the list or the file; wider screens show both. */}
            <div className={cx("min-h-0 w-full shrink-0 flex-col border-line md:flex md:w-80 md:border-r", picked ? "hidden" : "flex")}>
              <div className="flex shrink-0 gap-1 px-2 pt-2">
                {(["recent", "tree"] as const).map((t) => (
                  <button
                    key={t}
                    onClick={() => setTab(t)}
                    className={cx("rounded-md px-3 py-1 text-[0.9em]", tab === t ? "bg-raised text-accent" : "text-muted hover:bg-hover")}
                    data-tab={t}
                  >
                    {t === "recent" ? "Recently changed" : "All files"}
                  </button>
                ))}
              </div>
              <div className="min-h-0 flex-1 overflow-y-auto overscroll-contain px-1 py-2">
                {tab === "recent" ? (
                  <RecentList key={nonce} hostId={hostId} current={picked?.path} onPick={pick} />
                ) : (
                  <Tree key={nonce} hostId={hostId} current={picked?.path} onPick={pick} />
                )}
              </div>
            </div>
            <div className={cx("min-h-0 min-w-0 flex-1 flex-col", picked ? "flex" : "hidden md:flex")}>
              {picked ? (
                <Viewer hostId={hostId} file={picked} onBack={() => setPicked(null)} />
              ) : (
                <div className="flex flex-1 items-center justify-center p-6 text-center text-muted">Pick a file to look at it.</div>
              )}
            </div>
          </div>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

function Row({ active, depth = 0, onClick, children, title }: { active?: boolean; depth?: number; onClick: () => void; children: React.ReactNode; title?: string }) {
  return (
    <button
      onClick={onClick}
      title={title}
      className={cx("flex w-full min-w-0 items-center gap-1.5 rounded-md py-1 pr-2 text-left hover:bg-hover", active ? "bg-raised text-accent" : "text-fg2")}
      style={{ paddingLeft: `${0.5 + depth * 0.9}rem` }}
    >
      {children}
    </button>
  );
}

function RecentList({ hostId, current, onPick }: { hostId: string; current?: string; onPick: (p: string, size: number) => void }) {
  const [files, setFiles] = useState<RecentFile[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    getJson<{ files: RecentFile[] }>(`/api/files/recent?${q(hostId, "")}`).then(
      (r) => setFiles(r.files),
      (e: Error) => setError(e.message),
    );
  }, [hostId]);
  if (error) return <div className="px-3 py-2 text-bad">✗ {error}</div>;
  if (!files) return <div className="px-3 py-2 text-muted">Looking…</div>;
  if (!files.length) return <div className="px-3 py-2 text-muted">No files here.</div>;
  return (
    <>
      {files.map((f) => {
        const slash = f.path.lastIndexOf("/");
        return (
          <Row key={f.path} active={current === f.path} onClick={() => onPick(f.path, f.size)} title={f.path}>
            <FileIcon name={f.path} />
            <span className="min-w-0 flex-1">
              <span className="block truncate">{f.path.slice(slash + 1)}</span>
              <span className="flex gap-2 text-[0.82em] text-muted">
                <span className="min-w-0 truncate">{slash > 0 ? f.path.slice(0, slash) : "."}</span>
                <span className="ml-auto shrink-0 text-dim">{ago(f.mtime)}</span>
              </span>
            </span>
          </Row>
        );
      })}
    </>
  );
}

function Tree({ hostId, current, onPick }: { hostId: string; current?: string; onPick: (p: string, size: number | null) => void }) {
  const [dirs, setDirs] = useState<Map<string, DirEntry[] | string>>(new Map());
  const [open, setOpen] = useState<Set<string>>(new Set([""]));
  const load = useCallback(
    (path: string) => {
      getJson<{ entries: DirEntry[] }>(`/api/files/list?${q(hostId, path)}`).then(
        (r) => setDirs((d) => new Map(d).set(path, r.entries)),
        (e: Error) => setDirs((d) => new Map(d).set(path, e.message)),
      );
    },
    [hostId],
  );
  useEffect(() => load(""), [load]);
  const toggle = (path: string) => {
    setOpen((o) => {
      const n = new Set(o);
      if (n.has(path)) n.delete(path);
      else {
        n.add(path);
        if (!dirs.has(path)) load(path);
      }
      return n;
    });
  };
  const render = (path: string, depth: number): React.ReactNode => {
    const entries = dirs.get(path);
    if (entries === undefined) return <div className="py-1 text-muted" style={{ paddingLeft: `${0.5 + depth * 0.9}rem` }}>…</div>;
    if (typeof entries === "string") return <div className="py-1 text-bad" style={{ paddingLeft: `${0.5 + depth * 0.9}rem` }}>✗ {entries}</div>;
    if (!entries.length && depth > 0) return <div className="py-1 text-dim" style={{ paddingLeft: `${0.5 + depth * 0.9}rem` }}>empty</div>;
    return entries.map((e) => {
      const p = path ? `${path}/${e.name}` : e.name;
      if (!e.dir)
        return (
          <Row key={p} depth={depth} active={current === p} onClick={() => onPick(p, e.size)} title={`${p} · ${bytes(e.size)}`}>
            <span className="w-3.5 shrink-0" />
            <FileIcon name={e.name} />
            <span className="min-w-0 flex-1 truncate">{e.name}</span>
          </Row>
        );
      const isOpen = open.has(p);
      return (
        <div key={p}>
          <Row depth={depth} onClick={() => toggle(p)} title={p}>
            {isOpen ? <ChevronDown size={14} className="shrink-0 text-muted" /> : <ChevronRight size={14} className="shrink-0 text-muted" />}
            <Folder size={14} className={cx("shrink-0", e.skip ? "text-dim" : "text-soft")} />
            <span className={cx("min-w-0 flex-1 truncate", e.skip && "text-muted")}>{e.name}</span>
          </Row>
          {isOpen && render(p, depth + 1)}
        </div>
      );
    });
  };
  return <>{render("", 0)}</>;
}

function FileIcon({ name }: { name: string }) {
  return IMAGE.test(name) ? <FileImage size={14} className="shrink-0 text-info" /> : <File size={14} className="shrink-0 text-muted" />;
}

type Body = { kind: "loading" } | { kind: "text"; html: string; lines: number } | { kind: "binary" } | { kind: "big" } | { kind: "error"; message: string };

function Viewer({ hostId, file, onBack }: { hostId: string; file: Picked; onBack: () => void }) {
  const name = file.path.split("/").pop() ?? file.path;
  const isImage = IMAGE.test(name);
  const isVideo = VIDEO.test(name);
  const [body, setBody] = useState<Body>({ kind: "loading" });

  useEffect(() => {
    if (isImage || isVideo) return;
    if (BINARY.test(name)) return setBody({ kind: "binary" });
    if (file.size !== null && file.size > MAX_TEXT) return setBody({ kind: "big" });
    let live = true;
    setBody({ kind: "loading" });
    fetch(rawUrl(hostId, file), { credentials: "same-origin", cache: "no-store" })
      .then(async (r) => {
        if (!r.ok) throw new Error((await r.json().catch(() => ({}))).error ?? `The server said ${r.status}`);
        const buf = await r.arrayBuffer();
        if (buf.byteLength > MAX_TEXT) return setBody({ kind: "big" });
        const head = new Uint8Array(buf, 0, Math.min(buf.byteLength, 8000));
        if (head.includes(0)) return live && setBody({ kind: "binary" });
        const text = new TextDecoder().decode(buf);
        const lang = langOf(name) ?? (name.toLowerCase() === "makefile" ? "makefile" : undefined);
        // Past MAX_HIGHLIGHT it's plain text: highlighting would freeze a phone.
        const hl = buf.byteLength <= MAX_HIGHLIGHT ? lang : undefined;
        if (live) setBody({ kind: "text", html: highlight(text, hl), lines: text.split("\n").length });
      })
      .catch((e: Error) => live && setBody({ kind: "error", message: e.message }));
    return () => {
      live = false;
    };
  }, [hostId, file, name, isImage, isVideo]);

  return (
    <>
      <div className="flex shrink-0 items-center gap-1 border-b border-line/60 px-2 py-1">
        <IconButton label="Back to the list" onClick={onBack} className="md:hidden" data-action="files-back">
          <ArrowLeft size={17} />
        </IconButton>
        <div className="min-w-0 flex-1 px-1">
          <div className="truncate text-fg" title={file.path}>
            {name}
          </div>
          <div className="truncate text-[0.82em] text-muted">
            {file.path}
            {file.size !== null && ` · ${bytes(file.size)}`}
          </div>
        </div>
        {(isImage || isVideo) && (
          <a href={rawUrl(hostId, file)} target="_blank" rel="noopener noreferrer" aria-label="Open in a new tab" title="Open in a new tab" className={ICON_LINK}>
            <ExternalLink size={15} />
          </a>
        )}
        <a href={rawUrl(hostId, file, true)} download={name} aria-label="Download" title="Download" className={ICON_LINK} data-action="files-download">
          <Download size={15} />
        </a>
      </div>
      <div className="min-h-0 flex-1 overflow-auto overscroll-contain">
        {isImage ? (
          <div className="flex min-h-full items-center justify-center p-3 checkerboard">
            <img src={rawUrl(hostId, file)} alt={name} className="max-h-full max-w-full object-contain" />
          </div>
        ) : isVideo ? (
          <div className="flex min-h-full items-center justify-center p-3">
            <video src={rawUrl(hostId, file)} controls className="max-h-full max-w-full" />
          </div>
        ) : body.kind === "loading" ? (
          <div className="p-4 text-muted">Loading…</div>
        ) : body.kind === "error" ? (
          <div className="p-4 text-bad">✗ {body.message}</div>
        ) : body.kind === "text" ? (
          <div className="file-view">
            <pre className="file-gutter" aria-hidden>
              {Array.from({ length: body.lines }, (_, i) => i + 1).join("\n")}
            </pre>
            <pre className="file-code">
              <code dangerouslySetInnerHTML={{ __html: body.html }} />
            </pre>
          </div>
        ) : (
          <div className="flex flex-col items-center gap-3 p-8 text-center text-muted">
            {body.kind === "big" ? "That file is too big to show here." : "That file isn't text."}
            <a
              href={rawUrl(hostId, file, true)}
              download={name}
              className="inline-flex h-8 items-center gap-2 rounded-md border border-line-active px-3 text-[0.9em] text-fg hover:bg-hover"
            >
              <Download size={14} /> Download it
            </a>
          </div>
        )}
      </div>
    </>
  );
}
