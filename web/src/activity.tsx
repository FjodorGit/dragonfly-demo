import { createSignal, For, Show } from "solid-js"

import { type Activity as Event, count, type Primer, when } from "~/primer"

/** Several answers written in one run, without a word on why, are one entry. */
type Entry = { at: string; kind: Event["kind"]; events: Event[] }

const RUN = 60 * 60_000
const ENTRIES = 5
const MORE = 10

function entries(events: Event[]): Entry[] {
  const out: Entry[] = []
  for (const e of events) {
    const last = out.at(-1)
    const quiet = (e.kind === "answered" || e.kind === "rewritten") && !e.detail
    const source = e.kind === "source"
    if (
      (quiet || source) &&
      last?.kind === e.kind &&
      (source || !last.events[0].detail) &&
      last.events[0].reason === e.reason &&
      Date.parse(last.events.at(-1)!.at) - Date.parse(e.at) < RUN
    ) {
      last.events.push(e)
    } else {
      out.push({ at: e.at, kind: e.kind, events: [e] })
    }
  }
  return out
}

const WHY: Record<string, string> = {
  figure: "A figure it cited was replaced by a newer one.",
  retired: "A document it relied on was read again.",
  rules: "The way answers are checked changed.",
  subquestions: "The question was split anew.",
  manual: "Written again by hand."
}

/** A source's new state, as a verb. */
const SOURCE: Record<string, string> = {
  followed: "Now following",
  quiet: "Stopped following",
  demoted: "Paused",
  healthy: "Reading again from"
}

const visits = new Map<string, number>()

/** The reader's visit before this page load, kept in the browser; 0 on the first. */
function lastVisit(company: string): number {
  if (!visits.has(company)) {
    const key = `dragonfly:visit:${company}`
    visits.set(company, Number(localStorage.getItem(key) ?? 0))
    localStorage.setItem(key, String(Date.now()))
  }
  return visits.get(company)!
}

/** What the system did on its own lately, newest first. */
export function Activity(props: { primer: Primer }) {
  const seen = lastVisit(props.primer.name)
  const all = () => entries(props.primer.activity)
  const [shown, setShown] = createSignal(ENTRIES)
  const number = (id: number | undefined) => props.primer.questions.findIndex(q => q.id === id) + 1
  const ask = (e: Event) => (
    <a href={`#${e.question}`} class="font-medium hover:underline hover:underline-offset-3">
      {e.subject}
    </a>
  )
  return (
    <Show
      when={props.primer.activity.length}
    >
      <section aria-label="What changed">
        <ol class="rows">
          <For each={all().slice(0, shown())}>
            {entry => {
              const e = entry.events[0]
              const many = entry.events.length > 1
              return (
                <li class="grid gap-x-6 gap-y-1 py-2.5 text-sm leading-snug sm:grid-cols-[7.5rem_minmax(0,1fr)]">
                  <p class="listing pt-0.5 text-muted-foreground">
                    {when(entry.at)}
                    <Show when={Date.parse(entry.at) > seen && seen > 0}>
                      <span class="eyebrow ml-2 text-brand">New</span>
                    </Show>
                  </p>
                  <div>
                  <p class="text-pretty">
                    {(() => {
                      switch (entry.kind) {
                        case "read":
                          return `Read ${count(e.count ?? 0, "document")}`
                        case "answered":
                        case "rewritten": {
                          const verb = entry.kind === "answered" ? "answered" : "rewritten"
                          if (many) {
                            return `Answers ${verb}: questions ${entry.events
                              .map(x => number(x.question))
                              .sort((a, b) => a - b)
                              .join(", ")}`
                          }
                          return (
                            <>
                              {entry.kind === "answered" ? "Answered" : "Answer rewritten"}:{" "}
                              {ask(e)}
                            </>
                          )
                        }
                        case "held":
                          return (
                            <>
                              Answer stands after {count(e.count ?? 0, "new fact")}: {ask(e)}
                            </>
                          )
                        case "question":
                          return <>New question: {ask(e)}</>
                        case "figure":
                          return `Figure replaced: ${e.subject}`
                        case "source":
                          return `${SOURCE[e.reason ?? ""]} ${names(entry.events.map(x => x.subject ?? ""))}`
                      }
                    })()}
                  </p>
                  <p class="mt-1 line-clamp-3 text-pretty text-muted-foreground empty:hidden">
                    {entry.kind === "read"
                      ? sites(e.sites ?? [])
                      : entry.kind === "source" && many
                        ? ""
                        : (e.detail ?? (e.reason ? WHY[e.reason] : ""))}
                  </p>
                  </div>
                </li>
              )
            }}
          </For>
        </ol>
        <div class="mt-1 flex gap-x-5">
          <Show when={shown() < all().length}>
            <button class="text-button" onClick={() => setShown(shown() + MORE)}>
              Show {Math.min(MORE, all().length - shown())} more
            </button>
          </Show>
          <Show when={shown() > ENTRIES}>
            <button class="text-button" onClick={() => setShown(ENTRIES)}>
              Show fewer
            </button>
          </Show>
        </div>
      </section>
    </Show>
  )
}

function names(all: string[]): string {
  if (all.length <= 3) return all.join(", ")
  return `${all.slice(0, 3).join(", ")} and ${count(all.length - 3, "other site")}`
}

function sites(all: string[]): string {
  if (!all.length) return ""
  const shown = all.slice(0, 3).join(", ")
  return all.length > 3
    ? `First read from ${shown} and ${count(all.length - 3, "other site")}.`
    : `First read from ${shown}.`
}
