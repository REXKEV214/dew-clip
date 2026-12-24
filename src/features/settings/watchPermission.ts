import type { MacPermission } from "../../shared/lib/macAccessibility";

/** Poll while permission is missing. Returning from System Settings also checks for revocation. */
export function watchPermission(show: AbortSignal, read: () => Promise<MacPermission>, update: (status: MacPermission) => void) {
  let timer: number | undefined;
  let revision = 0;
  const check = async () => {
    window.clearTimeout(timer);
    const request = ++revision;
    if (show.aborted || document.visibilityState !== "visible") return;
    let granted = false;
    try {
      const status = await read();
      granted = status.scope === "all";
      if (request === revision && !show.aborted) update(status);
    } catch (error) {
      console.error(error);
    }
    if (request === revision && !show.aborted && !granted) timer = window.setTimeout(check, 3000);
  };
  const stop = () => {
    revision++;
    window.clearTimeout(timer);
    window.removeEventListener("focus", check);
    show.removeEventListener("abort", stop);
  };
  window.addEventListener("focus", check);
  show.addEventListener("abort", stop, { once: true });
  void check();
  return stop;
}
