import { createSignal, onCleanup, Show } from "solid-js"

import { ago, getStatus, type RunStatus, when } from "~/primer"

const POLL = 15_000
/** Runs start every four hours; one missed and the primer is no longer being kept current. */
const STALE = 5 * 60 * 60_000

type State = { tone: "running" | "live" | "failed" | "stale" | "offline"; text: string; title?: string }

function state(s: RunStatus | null | undefined): State {
  if (s === undefined) return { tone: "offline", text: "Offline", title: "The server does not answer" }
  if (s?.running) {
    return { tone: "running", text: "Updating now", title: s.started ? `Started ${when(s.started)}` : undefined }
  }
  if (!s?.finished) return { tone: "stale", text: "Not run yet" }
  const checked = `checked ${ago(s.finished)}`
  if (s.error || s.failed.length) {
    return {
      tone: "failed",
      text: `Last update had errors · ${checked}`,
      title: s.error ?? `Failed: ${s.failed.join(", ")}`
    }
  }
  if (Date.now() - Date.parse(s.finished) > STALE) return { tone: "stale", text: `Paused · ${checked}` }
  return { tone: "live", text: `Live · ${checked}`, title: when(s.finished) }
}

/** A small light for whether the system is keeping the primer current, and an offer to reload
 *  once a run finishes while the page is open. */
export function Status() {
  const [status, setStatus] = createSignal<RunStatus | null | undefined>(null)
  const [newer, setNewer] = createSignal(false)
  let seen: string | null | undefined
  const poll = async () => {
    // Undefined when the server does not answer; null when it has no status to give.
    const s = await getStatus().catch(() => undefined)
    if (s && seen !== undefined && s.finished !== seen) setNewer(true)
    if (s) seen = s.finished
    setStatus(s)
  }
  poll()
  const timer = setInterval(() => document.visibilityState === "visible" && poll(), POLL)
  onCleanup(() => clearInterval(timer))
  const now = () => state(status())
  return (
    <Show when={status() !== null}>
      <p class="listing flex items-center gap-2 text-muted-foreground" role="status" title={now().title}>
        <span class={`light light-${now().tone}`} aria-hidden="true" />
        <span>{now().text}</span>
        <Show when={newer() && !status()?.running}>
          <button class="text-button py-0" onClick={() => location.reload()}>
            Reload for the update
          </button>
        </Show>
      </p>
    </Show>
  )
}
