import { For, Show } from "solid-js"

import { type Activity as Event, count, type Primer, when } from "~/primer"

/** Several answers written in one run, without a word on why, are one entry. */
type Entry = { at: string; kind: Event["kind"]; events: Event[] }

const RUN = 60 * 60_000
const ENTRIES = 8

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

/** What the system did on its own lately. Quiet: below the questions, in small type. */
export function Activity(props: { primer: Primer }) {
  const seen = lastVisit(props.primer.name)
  const number = (id: number | undefined) => props.primer.questions.findIndex(q => q.id === id) + 1
  const ask = (e: Event) => (
    <a href={`#${e.question}`} class="hover:underline hover:underline-offset-3">
      {e.subject}
    </a>
  )
  return (
    <Show when={props.primer.activity.length}>
      <section aria-labelledby="activity" class="mt-10 border-t border-foreground pt-2">
        <h2 id="activity" class="listing font-semibold">
          What changed
        </h2>
        <ol class="mt-3 grid gap-x-10 gap-y-5 sm:grid-cols-2 lg:grid-cols-4">
          <For each={entries(props.primer.activity).slice(0, ENTRIES)}>
            {entry => {
              const e = entry.events[0]
              const many = entry.events.length > 1
              return (
                <li class="text-sm leading-snug">
                  <p class="listing text-muted-foreground">
                    {when(entry.at)}
                    <Show when={Date.parse(entry.at) > seen && seen > 0}>
                      <span class="ml-2 font-semibold text-foreground">New</span>
                    </Show>
                  </p>
                  <p class="mt-0.5 text-pretty">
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
                  <p class="mt-1 line-clamp-3 text-pretty text-muted-foreground">
                    {entry.kind === "read"
                      ? sites(e.sites ?? [])
                      : entry.kind === "source" && many
                        ? ""
                        : (e.detail ?? (e.reason ? WHY[e.reason] : ""))}
                  </p>
                </li>
              )
            }}
          </For>
        </ol>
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
