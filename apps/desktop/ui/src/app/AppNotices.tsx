/**
 * Notices above every screen (ULTRAPLAN 7.5, 7.7): a ready or blocking update, problems the start
 * self-test found (an old WebView2 Runtime, a full drive, an assistant entry that needs repair,
 * an answer engine Windows blocked), the integrity notice ("Rebuilding search for your
 * libraries", or the date of the backup the catalog came back from) and the result of a data
 * folder move. Each is the UI's own English or Greek sentence for the core's kind.
 */
import { useEffect, useState } from "react";
import { Banner } from "@astryxdesign/core/Banner";
import { Button } from "@astryxdesign/core/Button";
import { VStack } from "@astryxdesign/core/Stack";
import { catalogs, fill, localeOf, plural, useCopy, type Copy } from "../copy";
import { kindText } from "../copy/kinds";
import type { AppNotices as Notices, MoveResult, StartCheck, StartReport } from "../ipc/bindings";
import { invokeOptional } from "../ipc/client";
import { bannerKind, UpdateBanner, useUpdateStatus } from "./Updates";

/** The start self-test's failed checks, as UI text (`runtime` checks use the runtime kinds). */
export function startProblems(report: StartReport | null | undefined, copy: Copy): Array<{ check: StartCheck; text: string }> {
  if (!report || !Array.isArray(report.checks)) {
    return [];
  }
  return report.checks
    .filter((check) => !check.ok && check.kind)
    .map((check) => {
      const values = { version: check.detail ?? "?", mb: check.detail ?? "?" };
      const text =
        check.id === "runtime"
          ? kindText(copy, "runtime", check.kind, values)
          : kindText(copy, "start", check.kind, values);
      return { check, text: text ?? copy.startProblemTitle };
    });
}

/** The data-move result line: where the data is now, or why the move stopped. */
export function moveResultText(result: MoveResult, copy: Copy): { ok: boolean; title: string; body: string | null } {
  if (result.ok) {
    const left = result.left_behind ?? 0;
    return {
      ok: true,
      title: fill(copy.repMovedData, { folder: result.to }),
      body: left > 0 ? plural(left, copy.repMovedDataLeftOne, copy.repMovedDataLeft) : null,
    };
  }
  return { ok: false, title: copy.repMoveDataFailed, body: kindText(copy, "repair", result.kind ?? "io") };
}

/** "2026-12-24" as a long date in the UI language ("24 December 2026", "24 Δεκεμβρίου 2026"). */
export function backupDate(raw: string | null | undefined, language: "en" | "el"): string {
  const match = /^(\d{4})-(\d{2})-(\d{2})/.exec(raw ?? "");
  if (!match) {
    return raw ?? "?";
  }
  const date = new Date(Number(match[1]), Number(match[2]) - 1, Number(match[3]));
  return new Intl.DateTimeFormat(localeOf(language), { dateStyle: "long" }).format(date);
}

export function integrityText(notice: Notices["integrity"], copy: Copy): string | null {
  if (!notice) {
    return null;
  }
  const language = copy === catalogs.el ? "el" : "en";
  return kindText(copy, "integrity", notice.kind, { date: backupDate(notice.backup_date, language) });
}

/** Read once per start and shared by every mount (the move result is handed out once by the core). */
let startReport: Promise<StartReport | null> | null = null;
let notices: Promise<Notices | null> | null = null;
const dismissed = new Set<string>();

export function resetAppNoticesForTests() {
  startReport = null;
  notices = null;
  dismissed.clear();
}

type AppNoticesProps = {
  onRepair: () => void;
  onConnect: () => void;
};

export function AppNotices({ onRepair, onConnect }: AppNoticesProps) {
  const copy = useCopy();
  const [report, setReport] = useState<StartReport | null>(null);
  const [found, setFound] = useState<Notices | null>(null);
  const [update, setUpdate] = useUpdateStatus();
  const [, setTick] = useState(0);

  useEffect(() => {
    let mounted = true;
    startReport ??= invokeOptional<StartReport | null>("app_self_test").then(
      (value) => value ?? null,
      () => null,
    );
    notices ??= invokeOptional<Notices | null>("app_notices").then(
      (value) => value ?? null,
      () => null,
    );
    void startReport.then((value) => mounted && setReport(value));
    void notices.then((value) => mounted && setFound(value));
    return () => {
      mounted = false;
    };
  }, []);

  function dismiss(id: string) {
    dismissed.add(id);
    setTick((n) => n + 1);
  }

  const problems = startProblems(report, copy).filter(({ check }) => !dismissed.has(`start-${check.id}`));
  const integrity = dismissed.has("integrity") ? null : integrityText(found?.integrity ?? null, copy);
  const moved = found?.data_move && !dismissed.has("move") ? moveResultText(found.data_move, copy) : null;
  const updateKind = bannerKind(update);
  const showUpdate = updateKind === "blocked" || (updateKind === "ready" && !dismissed.has("update"));
  if (!showUpdate && problems.length === 0 && !integrity && !moved) {
    return null;
  }
  // Two or more start notices fold into one "N things need attention" banner, so at 560 px the
  // screen's own heading and buttons stay above the fold (UX3-15). The update banner stays on
  // its own: it carries the update's action.
  const count = problems.length + (integrity ? 1 : 0) + (moved ? 1 : 0);
  const stacked = renderNotices();

  return (
    <VStack gap={3} paddingBlockEnd={5}>
      {showUpdate ? <UpdateBanner status={update} setStatus={setUpdate} onLater={() => dismiss("update")} /> : null}
      {count >= 2 ? (
        <Banner status="warning" title={fill(copy.noticesMany, { count })} collapsible={{ defaultIsOpen: false }}>
          <VStack gap={3}>{stacked}</VStack>
        </Banner>
      ) : (
        stacked
      )}
    </VStack>
  );

  function renderNotices() {
    return [
      ...problems.map(({ check, text }) => {
        const action =
          check.kind === "assistant_entry_broken"
            ? { label: copy.navConnect, run: onConnect }
            : check.kind === "disk_low" || check.id === "runtime"
              ? { label: copy.helpRepair, run: onRepair }
              : null;
        return (
          <Banner
            key={check.id}
            status="warning"
            title={copy.startProblemTitle}
            description={text}
            endContent={action ? <Button label={action.label} variant="secondary" onClick={action.run} /> : undefined}
            isDismissable
            onDismiss={() => dismiss(`start-${check.id}`)}
            dismissLabel={copy.noticeClose}
          />
        );
      }),
      integrity ? (
        <Banner
          key="integrity"
          status={found?.integrity?.kind === "corpus_rebuilding" ? "info" : "warning"}
          title={integrity}
          isDismissable
          onDismiss={() => dismiss("integrity")}
          dismissLabel={copy.noticeClose}
        />
      ) : null,
      moved ? (
        <Banner
          key="move"
          status={moved.ok ? "success" : "error"}
          title={moved.title}
          description={moved.body ?? undefined}
          isDismissable
          onDismiss={() => dismiss("move")}
          dismissLabel={copy.noticeClose}
        />
      ) : null,
    ];
  }
}
