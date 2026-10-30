import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { open } from "@tauri-apps/plugin-dialog";
import {
  BookOpen,
  Copy,
  Download,
  ExternalLink,
  FileDown,
  FolderOpen,
  GitBranch,
  Globe,
  LoaderCircle,
  Lock,
  Plus,
  RefreshCw,
  Timer,
  Trash2,
  X,
} from "lucide-react";
import { toast } from "sonner";

import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Separator } from "@/components/ui/separator";
import { Switch } from "@/components/ui/switch";
import {
  api,
  onAccelDone,
  onAccelProgress,
} from "@/lib/tauri";
import { cn, copyText, errorMessage, formatBytes, randomId } from "@/lib/utils";
import type {
  AccelStatus,
  DownloadTask,
  EchStatus,
  MirrorSource,
  MirrorTest,
  RewriteOutcome,
} from "@/types/accel";

// 学习资源导航(全部为合法文献获取渠道;文案走 i18n)。
const STUDY_RESOURCES = [
  { url: "https://www.nstl.gov.cn", titleKey: "accel.study.nstlTitle", descKey: "accel.study.nstlDesc" },
  { url: "https://unpaywall.org", titleKey: "accel.study.unpaywallTitle", descKey: "accel.study.unpaywallDesc" },
  { url: "https://doaj.org", titleKey: "accel.study.doajTitle", descKey: "accel.study.doajDesc" },
  { url: "https://scholar.lanfanshu.cn", titleKey: "accel.study.scholarTitle", descKey: "accel.study.scholarDesc" },
  { url: "https://openaccessbutton.org", titleKey: "accel.study.oaButtonTitle", descKey: "accel.study.oaButtonDesc" },
  { url: "https://arxiv.org", titleKey: "accel.study.arxivTitle", descKey: "accel.study.arxivDesc" },
] as const;

export function AccelPage() {
  const { t } = useTranslation();
  const [status, setStatus] = useState<AccelStatus | null>(null);
  const [tasks, setTasks] = useState<DownloadTask[]>([]);

  useEffect(() => {
    api.accelStatus().then(setStatus).catch((e) => toast.error(errorMessage(e)));
  }, []);

  // 下载事件:更新任务进度/结果(按 id 路由)。
  useEffect(() => {
    let unlistenProgress: (() => void) | null = null;
    let unlistenDone: (() => void) | null = null;
    void onAccelProgress((p) => {
      setTasks((prev) =>
        prev.map((task) =>
          task.id === p.id
            ? { ...task, received: p.received, total: p.total }
            : task,
        ),
      );
    }).then((fn) => (unlistenProgress = fn));
    void onAccelDone((d) => {
      setTasks((prev) =>
        prev.map((task) =>
          task.id === d.id
            ? {
                ...task,
                status: d.cancelled
                  ? "cancelled"
                  : d.error
                    ? "error"
                    : "done",
                path: d.path,
                error: d.error,
              }
            : task,
        ),
      );
      if (d.cancelled) toast.info(t("accel.download.cancelled"));
      else if (d.error) toast.error(t("accel.download.failed"), { description: d.error });
      else toast.success(t("accel.download.done"), { description: d.path });
    }).then((fn) => (unlistenDone = fn));
    return () => {
      unlistenProgress?.();
      unlistenDone?.();
    };
  }, [t]);

  return (
    <div className="mx-auto flex w-full max-w-3xl flex-col px-8 py-10">
      <header>
        <h1 className="text-xl font-semibold tracking-tight">
          {t("accel.title")}
        </h1>
        <p className="mt-1 text-sm text-muted-foreground">
          {t("accel.subtitle")}
        </p>
      </header>

      <div className="mt-8 flex flex-col gap-6">
        <HostsCard status={status} onStatus={setStatus} />
        <EchCard />
        <MirrorsCard status={status} onStatus={setStatus} />
        <DownloaderCard status={status} tasks={tasks} setTasks={setTasks} />
        <GitCloneCard status={status} onStatus={setStatus} />
        <StudyCard />
      </div>
    </div>
  );
}

// ---------------------------------------------------------------------------
// ECH 站点加速 (v0.9.0)
// ---------------------------------------------------------------------------

function EchCard() {
  const { t } = useTranslation();
  const [status, setStatus] = useState<EchStatus | null>(null);
  const [busy, setBusy] = useState<"toggle" | "uninstall" | null>(null);
  const [newDomain, setNewDomain] = useState("");
  const [adding, setAdding] = useState(false);

  useEffect(() => {
    api.echStatus().then(setStatus).catch((e) => toast.error(errorMessage(e)));
  }, []);

  async function toggle(enabled: boolean) {
    setBusy("toggle");
    try {
      const next = await api.echSetEnabled(enabled);
      setStatus(next);
      toast.success(t(enabled ? "accel.ech.enabledToast" : "accel.ech.disabledToast"));
    } catch (error) {
      toast.error(t("accel.ech.failedToast"), { description: errorMessage(error) });
    } finally {
      setBusy(null);
    }
  }

  async function uninstall() {
    setBusy("uninstall");
    try {
      const next = await api.echUninstall();
      setStatus(next);
      toast.success(t("accel.ech.uninstalledToast"));
    } catch (error) {
      toast.error(t("accel.ech.failedToast"), { description: errorMessage(error) });
    } finally {
      setBusy(null);
    }
  }

  async function addDomain() {
    const domain = newDomain.trim();
    if (!domain) return;
    setAdding(true);
    try {
      const probe = await api.echAddDomain(domain);
      if (probe.echAvailable) {
        setNewDomain("");
        setStatus(await api.echStatus());
        toast.success(t("accel.ech.domainAdded", { domain: probe.domain, endpoint: probe.usedEndpoint ?? "" }));
      } else {
        toast.error(t("accel.ech.domainRejected", { domain: probe.domain }), {
          description: probe.error ?? t("accel.ech.noEchHint"),
        });
      }
    } catch (error) {
      toast.error(errorMessage(error));
    } finally {
      setAdding(false);
    }
  }

  async function removeDomain(domain: string) {
    try {
      setStatus(await api.echRemoveDomain(domain));
    } catch (error) {
      toast.error(errorMessage(error));
    }
  }

  const enabled = status?.enabled ?? false;
  const listening = status?.listening ?? false;

  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center gap-2 text-base">
          <Lock className="size-4" strokeWidth={1.8} />
          {t("accel.ech.title")}
          {listening ? (
            <Badge
              variant="outline"
              className="border-emerald-600/30 bg-emerald-600/10 text-[11px] text-emerald-700 dark:border-success/30 dark:bg-success/10 dark:text-success"
            >
              {t("accel.ech.running")}
            </Badge>
          ) : null}
        </CardTitle>
        <CardDescription>{t("accel.ech.description")}</CardDescription>
      </CardHeader>
      <CardContent className="flex flex-col gap-4">
        {/* 状态摘要 */}
        <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
          <StateDot ok={listening} />
          {listening
            ? t("accel.ech.stateRunning", { listen: status?.listen ?? "" })
            : t("accel.ech.stateIdle")}
          <span className="opacity-50">·</span>
          <StateDot ok={status?.certsReady ?? false} />
          {t("accel.ech.stateCerts", { ready: status?.certsReady ?? false })}
          <span className="opacity-50">·</span>
          <StateDot ok={status?.hostsPresent ?? false} />
          {t("accel.ech.stateHosts", { present: status?.hostsPresent ?? false })}
        </div>

        {/* 域名列表 */}
        <div className="flex flex-wrap gap-1.5">
          {(status?.domains ?? []).map((domain) => (
            <span
              key={domain}
              className="inline-flex items-center gap-1.5 rounded-md border bg-muted/40 px-2 py-1 font-mono text-xs"
            >
              {domain}
              <button
                type="button"
                aria-label={t("accel.ech.removeDomain", { domain })}
                className="text-muted-foreground transition-colors hover:text-destructive"
                onClick={() => void removeDomain(domain)}
              >
                <X className="size-3" />
              </button>
            </span>
          ))}
        </div>

        {/* 添加域名 */}
        <div className="grid grid-cols-[1fr_auto] gap-3">
          <Input
            value={newDomain}
            onChange={(e) => setNewDomain(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && newDomain.trim() && !adding) void addDomain();
            }}
            placeholder={t("accel.ech.addPlaceholder")}
            className="font-mono text-[13px]"
            spellCheck={false}
          />
          <Button
            variant="outline"
            disabled={!newDomain.trim() || adding}
            onClick={() => void addDomain()}
          >
            {adding ? <LoaderCircle className="size-3.5 animate-spin" /> : <Plus className="size-3.5" />}
            {t("accel.ech.add")}
          </Button>
        </div>
        <p className="text-xs leading-relaxed text-muted-foreground">
          {t("accel.ech.addHint")}
        </p>

        {/* 操作区 */}
        <div className="flex items-center justify-between gap-3">
          <Button
            variant="ghost"
            size="sm"
            className="text-muted-foreground hover:text-destructive"
            disabled={busy !== null}
            onClick={() => void uninstall()}
          >
            {busy === "uninstall" ? (
              <LoaderCircle className="size-3.5 animate-spin" />
            ) : (
              <Trash2 className="size-3.5" />
            )}
            {t("accel.ech.uninstall")}
          </Button>
          <div className="flex items-center gap-2">
            {busy === "toggle" ? (
              <span className="text-xs text-muted-foreground">{t("accel.ech.toggling")}</span>
            ) : null}
            <Switch
              checked={enabled}
              disabled={busy !== null}
              onCheckedChange={(next) => void toggle(next)}
              aria-label={t("accel.ech.title")}
            />
          </div>
        </div>
      </CardContent>
    </Card>
  );
}

/** 小状态圆点（绿=正常，灰=未就绪）。 */
function StateDot({ ok }: { ok: boolean }) {
  return (
    <span
      className={cn(
        "inline-block size-1.5 rounded-full",
        ok ? "bg-emerald-500 dark:bg-success" : "bg-muted-foreground/40",
      )}
    />
  );
}

// ---------------------------------------------------------------------------
// GitHub hosts 加速
// ---------------------------------------------------------------------------

function HostsCard({
  status,
  onStatus,
}: {
  status: AccelStatus | null;
  onStatus: (s: AccelStatus) => void;
}) {
  const { t } = useTranslation();
  const [busy, setBusy] = useState<"on" | "off" | "refresh" | null>(null);

  async function toggle(enabled: boolean) {
    setBusy(enabled ? "on" : "off");
    try {
      onStatus(await api.accelSetHosts(enabled));
      toast.success(t(enabled ? "accel.hosts.enabledToast" : "accel.hosts.disabledToast"));
    } catch (error) {
      toast.error(t("accel.hosts.failedToast"), { description: errorMessage(error) });
    } finally {
      setBusy(null);
    }
  }

  async function refresh() {
    setBusy("refresh");
    try {
      onStatus(await api.accelRefreshHosts());
      toast.success(t("accel.hosts.refreshedToast"));
    } catch (error) {
      toast.error(t("accel.hosts.failedToast"), { description: errorMessage(error) });
    } finally {
      setBusy(null);
    }
  }

  const enabled = status?.hostsEnabled ?? false;

  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center gap-2 text-base">
          <Globe className="size-4" strokeWidth={1.8} />
          {t("accel.hosts.title")}
        </CardTitle>
        <CardDescription>{t("accel.hosts.description")}</CardDescription>
      </CardHeader>
      <CardContent className="flex items-center justify-between gap-6">
        <div className="flex min-w-0 flex-col gap-1">
          {enabled ? (
            <p className="truncate text-[13px] text-muted-foreground">
              {t("accel.hosts.updatedAt", { time: status?.hostsUpdateTime ?? "—" })}
              <span className="ml-2">
                {t("accel.hosts.entries", { count: status?.hostsEntryCount ?? 0 })}
              </span>
            </p>
          ) : (
            <p className="text-[13px] text-muted-foreground">
              {t("accel.hosts.offHint")}
            </p>
          )}
          {busy ? (
            <p className="text-xs text-muted-foreground/80">
              {t(busy === "refresh" ? "accel.hosts.refreshing" : "accel.hosts.busy")}
            </p>
          ) : null}
        </div>
        <div className="flex shrink-0 items-center gap-2">
          {enabled ? (
            <Button
              variant="outline"
              size="sm"
              disabled={busy !== null}
              onClick={() => void refresh()}
            >
              {busy === "refresh" ? (
                <LoaderCircle className="size-3.5 animate-spin" />
              ) : (
                <RefreshCw className="size-3.5" />
              )}
              {t("accel.hosts.refresh")}
            </Button>
          ) : null}
          <Switch
            checked={enabled}
            disabled={busy !== null}
            onCheckedChange={(next) => void toggle(next)}
            aria-label={t("accel.hosts.title")}
          />
        </div>
      </CardContent>
    </Card>
  );
}

// ---------------------------------------------------------------------------
// 镜像源管理
// ---------------------------------------------------------------------------

function MirrorsCard({
  status,
  onStatus,
}: {
  status: AccelStatus | null;
  onStatus: (s: AccelStatus) => void;
}) {
  const { t } = useTranslation();
  const [testing, setTesting] = useState(false);
  const [tests, setTests] = useState<Record<string, MirrorTest>>({});
  const [newName, setNewName] = useState("");
  const [newTemplate, setNewTemplate] = useState("");

  const mirrors = status?.mirrors ?? [];

  async function test() {
    setTesting(true);
    try {
      const results = await api.accelTestMirrors();
      setTests(Object.fromEntries(results.map((r) => [r.template, r])));
    } catch (error) {
      toast.error(errorMessage(error));
    } finally {
      setTesting(false);
    }
  }

  async function save(next: MirrorSource[]) {
    try {
      onStatus(await api.accelSaveMirrors(next));
    } catch (error) {
      toast.error(errorMessage(error));
    }
  }

  function toggleMirror(mirror: MirrorSource, enabled: boolean) {
    void save(
      mirrors.map((m) => (m.template === mirror.template ? { ...m, enabled } : m)),
    );
  }

  function removeMirror(mirror: MirrorSource) {
    void save(mirrors.filter((m) => m.template !== mirror.template));
  }

  function addMirror() {
    const name = newName.trim();
    const template = newTemplate.trim();
    if (!name || !template) {
      toast.error(t("accel.mirrors.addRequires"));
      return;
    }
    if (!template.includes("{url}") && !template.endsWith("/")) {
      toast.error(t("accel.mirrors.addTemplateHint"));
      return;
    }
    if (mirrors.some((m) => m.template === template)) {
      toast.error(t("accel.mirrors.addDuplicate"));
      return;
    }
    setNewName("");
    setNewTemplate("");
    void save([...mirrors, { template, name, enabled: true }]);
  }

  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center gap-2 text-base">
          <Timer className="size-4" strokeWidth={1.8} />
          {t("accel.mirrors.title")}
        </CardTitle>
        <CardDescription>{t("accel.mirrors.description")}</CardDescription>
      </CardHeader>
      <CardContent className="flex flex-col gap-4">
        {mirrors.map((mirror, index) => {
          const test = tests[mirror.template];
          const isDirect = mirror.template === "";
          return (
            <div key={mirror.template || "direct"}>
              {index > 0 ? <Separator className="mb-4" /> : null}
              <div className="flex items-center gap-3">
                <div className="flex min-w-0 flex-1 flex-col gap-0.5">
                  <div className="flex items-center gap-2">
                    <p className="text-sm font-medium leading-none">{mirror.name}</p>
                    {isDirect ? (
                      <Badge variant="outline" className="text-[11px] text-muted-foreground">
                        {t("accel.mirrors.direct")}
                      </Badge>
                    ) : null}
                    {test ? (
                      test.ok ? (
                        <Badge
                          variant="outline"
                          className="border-emerald-600/30 bg-emerald-600/10 text-[11px] text-emerald-700 dark:border-success/30 dark:bg-success/10 dark:text-success"
                        >
                          {t("accel.mirrors.latency", { ms: test.latencyMs ?? 0 })}
                        </Badge>
                      ) : (
                        <Badge variant="outline" className="border-destructive/30 bg-destructive/10 text-[11px] text-destructive">
                          {t("accel.mirrors.unreachable")}
                        </Badge>
                      )
                    ) : null}
                  </div>
                  <p className="truncate font-mono text-xs text-muted-foreground">
                    {isDirect ? "https://github.com/…" : mirror.template}
                  </p>
                </div>
                {!isDirect ? (
                  <Button
                    variant="ghost"
                    size="icon"
                    className="size-8 text-muted-foreground hover:text-destructive"
                    aria-label={t("accel.mirrors.remove")}
                    onClick={() => removeMirror(mirror)}
                  >
                    <Trash2 className="size-3.5" />
                  </Button>
                ) : null}
                <Switch
                  checked={mirror.enabled}
                  onCheckedChange={(next) => toggleMirror(mirror, next)}
                  aria-label={mirror.name}
                />
              </div>
            </div>
          );
        })}

        <div className="flex items-center justify-between">
          <p className="text-xs text-muted-foreground">{t("accel.mirrors.fallbackHint")}</p>
          <Button variant="outline" size="sm" disabled={testing} onClick={() => void test()}>
            {testing ? (
              <LoaderCircle className="size-3.5 animate-spin" />
            ) : (
              <Timer className="size-3.5" />
            )}
            {t(testing ? "accel.mirrors.testing" : "accel.mirrors.test")}
          </Button>
        </div>

        <Separator />
        <div className="grid grid-cols-[140px_1fr_auto] items-center gap-3">
          <Input
            value={newName}
            onChange={(e) => setNewName(e.target.value)}
            placeholder={t("accel.mirrors.addName")}
            className="text-[13px]"
          />
          <Input
            value={newTemplate}
            onChange={(e) => setNewTemplate(e.target.value)}
            placeholder={t("accel.mirrors.addTemplate")}
            className="font-mono text-[13px]"
            spellCheck={false}
          />
          <Button variant="outline" size="sm" onClick={addMirror}>
            <Plus className="size-3.5" />
            {t("accel.mirrors.add")}
          </Button>
        </div>
      </CardContent>
    </Card>
  );
}

// ---------------------------------------------------------------------------
// 加速下载器
// ---------------------------------------------------------------------------

function DownloaderCard({
  status,
  tasks,
  setTasks,
}: {
  status: AccelStatus | null;
  tasks: DownloadTask[];
  setTasks: (updater: (prev: DownloadTask[]) => DownloadTask[]) => void;
}) {
  const { t } = useTranslation();
  const [url, setUrl] = useState("");
  const [dir, setDir] = useState(status?.downloadDir ?? "");
  const [preview, setPreview] = useState<RewriteOutcome | null>(null);
  // 目录默认值随 status 首次加载生效(用户手动改过后不再覆盖)。
  const dirTouched = useRef(false);
  useEffect(() => {
    if (!dirTouched.current && status?.downloadDir) setDir(status.downloadDir);
  }, [status?.downloadDir]);

  // 输入防抖:自动预览改写链接。
  useEffect(() => {
    const trimmed = url.trim();
    if (!trimmed) {
      setPreview(null);
      return;
    }
    const timer = setTimeout(() => {
      api
        .accelRewriteUrl(trimmed)
        .then(setPreview)
        .catch(() => setPreview(null));
    }, 400);
    return () => clearTimeout(timer);
  }, [url]);

  async function chooseDir() {
    const selected = await open({ directory: true, multiple: false });
    if (typeof selected === "string" && selected) {
      dirTouched.current = true;
      setDir(selected);
      void api.accelSetDownloadDir(selected);
    }
  }

  const startDownload = useCallback(() => {
    const trimmed = url.trim();
    if (!trimmed) return;
    if (!dir) {
      toast.error(t("accel.download.dirRequired"));
      return;
    }
    const id = randomId();
    const name = trimmed.split(/[?#]/)[0].split("/").pop() || "download";
    setTasks((prev) => [
      { id, url: trimmed, name, received: 0, status: "downloading" as const },
      ...prev,
    ]);
    api.accelStartDownload(id, trimmed, dir).catch((error) => {
      setTasks((prev) => prev.filter((task) => task.id !== id));
      toast.error(errorMessage(error));
    });
  }, [url, dir, setTasks, t]);

  const unsupported = preview?.kind === "unsupported";

  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center gap-2 text-base">
          <FileDown className="size-4" strokeWidth={1.8} />
          {t("accel.download.title")}
        </CardTitle>
        <CardDescription>{t("accel.download.description")}</CardDescription>
      </CardHeader>
      <CardContent className="flex flex-col gap-4">
        <div className="grid grid-cols-[1fr_auto] gap-3">
          <Input
            value={url}
            onChange={(e) => setUrl(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !unsupported) startDownload();
            }}
            placeholder={t("accel.download.urlPlaceholder")}
            className="font-mono text-[13px]"
            spellCheck={false}
          />
          <Button disabled={!url.trim() || unsupported} onClick={startDownload}>
            <Download className="size-3.5" />
            {t("accel.download.start")}
          </Button>
        </div>

        <div className="flex items-center gap-3">
          <Button variant="outline" size="sm" onClick={() => void chooseDir()}>
            <FolderOpen className="size-3.5" />
            {t("accel.download.chooseDir")}
          </Button>
          <p className="min-w-0 flex-1 truncate font-mono text-xs text-muted-foreground">
            {dir || t("accel.download.noDir")}
          </p>
        </div>

        {unsupported ? (
          <p className="text-xs text-destructive">{t("accel.download.unsupported")}</p>
        ) : null}

        {preview && preview.candidates.length > 0 ? (
          <div className="flex flex-col gap-1.5 rounded-lg border bg-muted/30 p-3">
            <p className="text-xs font-medium text-muted-foreground">
              {t("accel.download.preview")}
            </p>
            {preview.candidates.map((candidate) => (
              <div
                key={candidate.url}
                className="flex items-center gap-2 text-xs"
              >
                <span className="w-28 shrink-0 truncate text-muted-foreground">
                  {candidate.name}
                </span>
                <span className="min-w-0 flex-1 truncate font-mono">
                  {candidate.url}
                </span>
                <Button
                  variant="ghost"
                  size="icon"
                  className="size-6 shrink-0"
                  aria-label={t("accel.download.copy")}
                  onClick={() => {
                    void copyText(candidate.url).then((ok) => {
                      if (ok) toast.success(t("accel.download.copied"));
                    });
                  }}
                >
                  <Copy className="size-3" />
                </Button>
              </div>
            ))}
          </div>
        ) : null}

        {tasks.length > 0 ? (
          <div className="flex flex-col gap-2">
            {tasks.map((task) => (
              <DownloadTaskRow key={task.id} task={task} />
            ))}
          </div>
        ) : null}
      </CardContent>
    </Card>
  );
}

function DownloadTaskRow({ task }: { task: DownloadTask }) {
  const { t } = useTranslation();
  const percent =
    task.total && task.total > 0
      ? Math.min(100, Math.round((task.received / task.total) * 100))
      : null;

  const statusText = () => {
    if (task.status === "done") return t("accel.download.done");
    if (task.status === "cancelled") return t("accel.download.cancelled");
    if (task.status === "error") return t("accel.download.failed");
    return percent !== null ? `${percent}%` : formatBytes(task.received);
  };

  return (
    <div className="flex flex-col gap-1.5 rounded-lg border p-3">
      <div className="flex items-center gap-2">
        <p className="min-w-0 flex-1 truncate font-mono text-xs">{task.name}</p>
        {task.status === "downloading" ? (
          <Button
            variant="ghost"
            size="icon"
            className="size-6"
            aria-label={t("accel.download.cancel")}
            onClick={() => void api.accelCancelDownload(task.id)}
          >
            <X className="size-3.5" />
          </Button>
        ) : null}
        <span
          className={cn(
            "shrink-0 text-xs",
            task.status === "error"
              ? "text-destructive"
              : task.status === "done"
                ? "text-emerald-600 dark:text-success"
                : "text-muted-foreground",
          )}
        >
          {statusText()}
        </span>
      </div>
      {task.status === "downloading" ? (
        <div className="h-1.5 overflow-hidden rounded-full bg-secondary">
          <div
            className="h-full rounded-full bg-primary transition-all"
            style={{ width: `${percent ?? 0}%` }}
          />
        </div>
      ) : null}
      {task.status === "error" && task.error ? (
        <p className="text-xs text-destructive/80">{task.error}</p>
      ) : null}
      {task.status === "done" && task.path ? (
        <p className="truncate font-mono text-[11px] text-muted-foreground">
          {task.path}
        </p>
      ) : null}
    </div>
  );
}

// ---------------------------------------------------------------------------
// Git clone 加速
// ---------------------------------------------------------------------------

function GitCloneCard({
  status,
  onStatus,
}: {
  status: AccelStatus | null;
  onStatus: (s: AccelStatus) => void;
}) {
  const { t } = useTranslation();
  const [busy, setBusy] = useState(false);

  // 可用于 clone 的镜像:启用的非直连源(gh-proxy 系支持 git smart HTTP)。
  const cloneMirrors = useMemo(
    () => (status?.mirrors ?? []).filter((m) => m.enabled && m.template !== ""),
    [status?.mirrors],
  );

  // 当前生效的 git 前缀反推模板(前缀 = template.replace("{url}", "https://github.com/"))。
  const activeTemplate = useMemo(() => {
    const prefix = status?.gitCloneMirror;
    if (!prefix?.endsWith("https://github.com/")) return null;
    return prefix.slice(0, -"https://github.com/".length) + "{url}";
  }, [status?.gitCloneMirror]);

  const [selected, setSelected] = useState<string>("");
  useEffect(() => {
    // 初始选择:当前生效镜像,否则第一个可用镜像。
    if (cloneMirrors.length > 0) {
      const current = cloneMirrors.find((m) => m.template === activeTemplate);
      setSelected(current ? current.template : cloneMirrors[0].template);
    }
  }, [cloneMirrors, activeTemplate]);

  async function toggle(enabled: boolean) {
    setBusy(true);
    try {
      onStatus(await api.accelSetGitClone(enabled, enabled ? selected : undefined));
      toast.success(t(enabled ? "accel.git.enabledToast" : "accel.git.disabledToast"));
    } catch (error) {
      toast.error(t("accel.git.failedToast"), { description: errorMessage(error) });
    } finally {
      setBusy(false);
    }
  }

  const enabled = status?.gitCloneEnabled ?? false;
  const disabledByEmpty = !enabled && cloneMirrors.length === 0;

  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center gap-2 text-base">
          <GitBranch className="size-4" strokeWidth={1.8} />
          {t("accel.git.title")}
        </CardTitle>
        <CardDescription>{t("accel.git.description")}</CardDescription>
      </CardHeader>
      <CardContent className="flex items-center justify-between gap-6">
        <div className="flex min-w-0 flex-col gap-1">
          {enabled ? (
            <p className="truncate font-mono text-xs text-muted-foreground">
              {status?.gitCloneMirror}
            </p>
          ) : (
            <p className="text-[13px] text-muted-foreground">
              {disabledByEmpty
                ? t("accel.git.noMirror")
                : t("accel.git.offHint")}
            </p>
          )}
        </div>
        <div className="flex shrink-0 items-center gap-2">
          {!enabled && cloneMirrors.length > 0 ? (
            <Select value={selected} onValueChange={setSelected}>
              <SelectTrigger className="w-40">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {cloneMirrors.map((m) => (
                  <SelectItem key={m.template} value={m.template}>
                    {m.name}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          ) : null}
          <Switch
            checked={enabled}
            disabled={busy || disabledByEmpty}
            onCheckedChange={(next) => void toggle(next)}
            aria-label={t("accel.git.title")}
          />
        </div>
      </CardContent>
    </Card>
  );
}

// ---------------------------------------------------------------------------
// arXiv 与学习资源
// ---------------------------------------------------------------------------

function StudyCard() {
  const { t } = useTranslation();
  const [url, setUrl] = useState("");
  const [rewritten, setRewritten] = useState("");

  useEffect(() => {
    const trimmed = url.trim();
    if (!trimmed) {
      setRewritten("");
      return;
    }
    const timer = setTimeout(() => {
      api
        .accelRewriteUrl(trimmed)
        .then((outcome) =>
          setRewritten(
            outcome.kind === "arxiv" ? outcome.candidates[0]?.url ?? "" : "",
          ),
        )
        .catch(() => setRewritten(""));
    }, 400);
    return () => clearTimeout(timer);
  }, [url]);

  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center gap-2 text-base">
          <BookOpen className="size-4" strokeWidth={1.8} />
          {t("accel.study.title")}
        </CardTitle>
        <CardDescription>{t("accel.study.description")}</CardDescription>
      </CardHeader>
      <CardContent className="flex flex-col gap-4">
        <div className="flex gap-3">
          <Input
            value={url}
            onChange={(e) => setUrl(e.target.value)}
            placeholder={t("accel.study.arxivPlaceholder")}
            className="font-mono text-[13px]"
            spellCheck={false}
          />
          {rewritten ? (
            <>
              <Button
                variant="outline"
                size="sm"
                className="shrink-0"
                aria-label={t("accel.study.copy")}
                onClick={() => {
                  void copyText(rewritten).then((ok) => {
                    if (ok) toast.success(t("accel.download.copied"));
                  });
                }}
              >
                <Copy className="size-3.5" />
              </Button>
              <a href={rewritten} target="_blank" rel="noreferrer" className="shrink-0">
                <Button size="sm">
                  <ExternalLink className="size-3.5" />
                  {t("accel.study.open")}
                </Button>
              </a>
            </>
          ) : null}
        </div>
        {rewritten ? (
          <p className="truncate font-mono text-xs text-muted-foreground">
            {rewritten}
          </p>
        ) : null}

        <Separator />
        <div className="grid grid-cols-2 gap-2.5">
          {STUDY_RESOURCES.map(({ url: href, titleKey, descKey }) => (
            <a
              key={href}
              href={href}
              target="_blank"
              rel="noreferrer"
              className="group flex flex-col gap-1 rounded-lg border p-3 transition-colors hover:border-primary/40 hover:bg-accent/40"
            >
              <span className="flex items-center gap-1.5 text-[13px] font-medium leading-none">
                {t(titleKey)}
                <ExternalLink className="size-3 text-muted-foreground opacity-0 transition-opacity group-hover:opacity-100" />
              </span>
              <span className="text-xs leading-relaxed text-muted-foreground">
                {t(descKey)}
              </span>
            </a>
          ))}
        </div>
      </CardContent>
    </Card>
  );
}
