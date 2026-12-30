import { useCallback, useEffect, useRef, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";

import { api, errorMessage } from "../api";
import type { AgentInfo } from "../types";

/** With every CLI found there is nothing left to look for. */
const somethingMissing = (list: AgentInfo[] | null) => list?.some((a) => !a.installed) ?? true;

/**
 * The agent CLIs a terminal can start, kept honest about which are installed
 * (D181). Installing one happens outside this app, or in one of its own
 * terminals, so nothing announces it: the answer is asked for again whenever
 * the user could be coming back from doing so.
 *
 * - The page opens or the window gets focus: PATH itself is read again, which
 *   waits for the user's shell and can take seconds. The list on screen stays
 *   up meanwhile and only the answer replaces it.
 * - The pointer reaches the launch buttons (`recheck`): only the directories
 *   already known are looked at. That is immediate, and it is what finds a CLI
 *   just installed from a terminal in this very window.
 *
 * `null` = no answer yet (invariant 10).
 */
export function useAgentCatalog(onError: (message: string) => void) {
  const [agents, setAgents] = useState<AgentInfo[] | null>(null);
  const agentsRef = useRef<AgentInfo[] | null>(null);
  const reading = useRef(false);
  /** Bumped by `adopt`, so a check that started before a save cannot put the
   *  list from before the save back. */
  const version = useRef(0);
  const onErrorRef = useRef(onError);
  onErrorRef.current = onError;

  const show = useCallback((list: AgentInfo[]) => {
    agentsRef.current = list;
    setAgents(list);
  }, []);

  /** Take a list a save or delete already returned. */
  const adopt = useCallback(
    (list: AgentInfo[]) => {
      version.current += 1;
      show(list);
    },
    [show],
  );

  const ask = useCallback(
    async (rereadPath: boolean) => {
      const started = version.current;
      const list = await api.agentCatalogList(rereadPath);
      if (version.current === started) show(list);
    },
    [show],
  );

  const reread = useCallback(async () => {
    if (reading.current) return;
    reading.current = true;
    try {
      if (agentsRef.current === null) await ask(false);
      await ask(true);
    } catch (e) {
      onErrorRef.current(errorMessage(e));
    } finally {
      reading.current = false;
    }
  }, [ask]);

  const recheck = useCallback(() => {
    if (reading.current || !somethingMissing(agentsRef.current)) return;
    ask(false).catch((e) => onErrorRef.current(errorMessage(e)));
  }, [ask]);

  useEffect(() => {
    void reread();
    const unlisten = getCurrentWindow().onFocusChanged(({ payload: focused }) => {
      if (focused && somethingMissing(agentsRef.current)) void reread();
    });
    return () => {
      void unlisten.then((f) => f());
    };
  }, [reread]);

  return { agents, adopt, recheck };
}
