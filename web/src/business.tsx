import type { JSX } from "@solidjs/web"
import { createSignal, For, Show } from "solid-js"

import { Opens } from "~/marks"
import { count, date, formName, type Named, type Note, type Primer } from "~/primer"

const SUBJECTS = 8

/** The company as its own filings put it, one row per aspect: a line to read at a glance, the
 *  filing's own words on request. */
export function Business(props: { primer: Primer }) {
  const named = (relation: Named["relation"]) =>
    props.primer.business.filter(n => n.relation === relation)
  const notes = (kind: Note["kind"]) => props.primer.notes.filter(n => n.kind === kind)
  const [all, setAll] = createSignal(false)
  return (
    <Show
      when={props.primer.business.length || props.primer.notes.length}
      fallback={<p class="text-muted-foreground">No filing has been read yet.</p>}
    >
      <dl class="border-b border-border">
        <Aspect title="Segments" items={named("segment")}>
          <ul class="grid gap-x-6 gap-y-3 sm:grid-cols-3">
            <For each={named("segment")}>
              {n => (
                <li title={n.quote}>
                  <p class="font-semibold leading-snug">{n.name}</p>
                  <Show when={n.detail}>
                    <p class="mt-0.5 text-sm leading-snug text-muted-foreground">{n.detail}</p>
                  </Show>
                </li>
              )}
            </For>
          </ul>
        </Aspect>
        <Show when={all()}>
          <NoteAspect title="How it makes money" notes={notes("revenue")} />
          <NoteAspect title="Competition" notes={notes("competition")} />
          <NoteAspect title="Risks" notes={notes("risk")} />
          <Aspect
            title="Management"
            items={named("executive")}
            more={named("executive").length > 2 ? () => <People items={named("executive").slice(2)} /> : undefined}
          >
            <p class="text-[0.9375rem] leading-relaxed">
              <Names items={named("executive").slice(0, 2)} detail />
            </p>
          </Aspect>
          <NamesAspect title="Products" items={named("product")} shown={10} />
          <NamesAspect title="Partners" items={named("partner")} shown={10} />
          <NamesAspect title="Pay peer group" items={named("peer")} shown={10} />
        </Show>
      </dl>
      <button
        class="text-button mt-2 inline-flex items-baseline gap-1.5"
        aria-expanded={all() ? "true" : "false"}
        onClick={() => setAll(!all())}
      >
        <Opens />
        {all() ? "Less" : "Revenue, competition, risks, management and products"}
      </button>
    </Show>
  )
}

/** A row: the aspect's name, the gist, and the rest when asked for. */
function Aspect(props: {
  title: string
  items: (Named | Note)[]
  more?: () => JSX.Element
  children: JSX.Element
}) {
  const [open, setOpen] = createSignal(false)
  return (
    <Show when={props.items.length}>
      <div class="grid gap-x-8 gap-y-1.5 border-t border-border py-4 sm:grid-cols-[10rem_minmax(0,1fr)]">
        <dt class="eyebrow pt-1 text-muted-foreground">{props.title}</dt>
        <dd class="min-w-0">
          {props.children}
          <Show when={props.more && open()}>
            <div class="mt-4">{props.more!()}</div>
          </Show>
          <div class="mt-1 flex flex-wrap items-baseline gap-x-4">
            <Show when={props.more}>
              <button
                class="text-button inline-flex items-baseline gap-1.5"
                aria-expanded={open() ? "true" : "false"}
                onClick={() => setOpen(!open())}
              >
                <Opens />
                {open() ? "Less" : "More"}
              </button>
            </Show>
            <Show when={!props.more || open()}>
              <Origin items={props.items} />
            </Show>
          </div>
        </dd>
      </div>
    </Show>
  )
}

/** The subjects in a line; the filing's passage on each when opened. */
function NoteAspect(props: { title: string; notes: Note[] }) {
  const subjects = () => [...new Set(props.notes.map(n => n.subject))]
  return (
    <Aspect
      title={props.title}
      items={props.notes}
      more={() => (
        <ul class="space-y-3 text-[0.9375rem] leading-relaxed text-pretty">
          <For each={props.notes}>
            {n => (
              <li>
                <span class="font-semibold">{n.subject}.</span> {n.quote}
              </li>
            )}
          </For>
        </ul>
      )}
    >
      <p class="text-[0.9375rem] leading-relaxed text-pretty">
        <Joined items={subjects().slice(0, SUBJECTS)} />
        <Show when={subjects().length > SUBJECTS}>
          <span class="text-muted-foreground"> and {count(subjects().length - SUBJECTS, "other")}</span>
        </Show>
      </p>
    </Aspect>
  )
}

function NamesAspect(props: { title: string; items: Named[]; shown: number }) {
  const hidden = () => props.items.length - props.shown
  return (
    <Aspect
      title={props.title}
      items={props.items}
      more={hidden() > 0 ? () => <p class="text-[0.9375rem] leading-relaxed"><Names items={props.items.slice(props.shown)} /></p> : undefined}
    >
      <p class="text-[0.9375rem] leading-relaxed">
        <Names items={props.items.slice(0, props.shown)} />
        <Show when={hidden() > 0}>
          <span class="text-muted-foreground"> and {count(hidden(), "other")}</span>
        </Show>
      </p>
    </Aspect>
  )
}

function People(props: { items: Named[] }) {
  return (
    <ul class="grid gap-x-6 gap-y-2 text-sm leading-snug sm:grid-cols-2">
      <For each={props.items}>
        {n => (
          <li title={n.quote}>
            <span class="font-medium">{n.name}</span>
            <Show when={n.detail}>
              <span class="block text-muted-foreground">{n.detail}</span>
            </Show>
          </li>
        )}
      </For>
    </ul>
  )
}

function Names(props: { items: Named[]; detail?: boolean }) {
  return (
    <Joined
      items={props.items.map(n => (
        <span title={n.quote}>
          {n.name}
          {props.detail && n.detail && <span class="text-muted-foreground">, {n.detail}</span>}
        </span>
      ))}
    />
  )
}

function Joined(props: { items: JSX.Element[] }) {
  return (
    <For each={props.items}>
      {(item, i) => (
        <>
          {item}
          <Show when={i() < props.items.length - 1}>
            <span class="text-muted-foreground"> · </span>
          </Show>
        </>
      )}
    </For>
  )
}

/** The newest filing of each form the items come from. */
function Origin(props: { items: (Named | Note)[] }) {
  const newest = () => {
    const by = new Map<string, Named | Note>()
    for (const n of props.items) {
      const seen = by.get(n.form ?? "")
      if (n.url && (!seen || (n.published ?? "") > (seen.published ?? ""))) by.set(n.form ?? "", n)
    }
    return [...by.values()]
  }
  return (
    <For each={newest()}>
      {n => (
        <a
          href={n.url!}
          target="_blank"
          rel="noreferrer"
          class="listing text-muted-foreground hover:text-foreground hover:underline"
        >
          {n.form ? formName(n.form) : "Filing"}
          {n.published && `, ${date(n.published)}`}
        </a>
      )}
    </For>
  )
}
