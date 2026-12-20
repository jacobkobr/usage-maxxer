import { useCallback, useEffect, useRef, useState } from "react";
import { errorMessage, onStateChanged } from "./api";

/** Load data via `fn`, reloading whenever the backend reports a change. */
export function useLive<T>(fn: () => Promise<T>, deps: unknown[] = []) {
  const [data, setData] = useState<T | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const fnRef = useRef(fn);
  fnRef.current = fn;
  const reload = useCallback(() => {
    fnRef
      .current()
      .then((d) => {
        setData(d);
        setError(null);
      })
      .catch((e) => setError(errorMessage(e)))
      .finally(() => setLoading(false));
  }, []);
  useEffect(() => {
    setLoading(true);
    reload();
    let unlisten: (() => void) | undefined;
    let cancelled = false;
    onStateChanged(reload)
      .then((u) => {
        if (cancelled) u();
        else unlisten = u;
      })
      .catch(() => {});
    return () => {
      cancelled = true;
      unlisten?.();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, deps);
  return { data, error, loading, reload, setData };
}

/** Current time, ticking every `ms` only while the document is visible. */
export function useNow(ms = 1000, base?: string | null): Date {
  const offset = useRef(0);
  // In simulation the backend clock differs from the wall clock; follow it.
  useEffect(() => {
    if (base) offset.current = new Date(base).getTime() - Date.now();
  }, [base]);
  const [now, setNow] = useState(() => new Date(Date.now() + offset.current));
  useEffect(() => {
    let id: number | undefined;
    const start = () => {
      stop();
      setNow(new Date(Date.now() + offset.current));
      id = window.setInterval(() => setNow(new Date(Date.now() + offset.current)), ms);
    };
    const stop = () => {
      if (id !== undefined) window.clearInterval(id);
      id = undefined;
    };
    const onVis = () => (document.hidden ? stop() : start());
    if (!document.hidden) start();
    document.addEventListener("visibilitychange", onVis);
    return () => {
      stop();
      document.removeEventListener("visibilitychange", onVis);
    };
  }, [ms, base]);
  return now;
}

/** Run an async action, tracking pending state and errors. */
export function useAction() {
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const run = useCallback(async <T,>(fn: () => Promise<T>): Promise<T | undefined> => {
    setPending(true);
    setError(null);
    try {
      return await fn();
    } catch (e) {
      setError(errorMessage(e));
      return undefined;
    } finally {
      setPending(false);
    }
  }, []);
  return { pending, error, run, setError };
}
