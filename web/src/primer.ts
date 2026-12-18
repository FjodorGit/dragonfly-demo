export type Claim = {
  id: number
  fact: number
  own_report: boolean
  statement: string
  quote: string
  attributed_to: string
  value: number | null
  scale: string | null
  unit: string | null
  site: string
  publisher: string | null
  form: string | null
  title: string | null
  url: string
  published: string | null
}

export type Point = { text: string; claim_ids: number[] }

/** Said once, however many claims report it; `sites` is how many sites carry it. */
export type Fact = {
  statement: string
  claim_ids: number[]
  sites: number
  own_report: boolean
}

/** Each passage opens with the point that the rest of it supports. */
export type Answer = {
  at: string
  partial: boolean
  conclusion: Point
  passages: Point[][]
  unanswered: string[]
  gaps: string[]
}

/** `facts` has the most reported first. */
export type Question = {
  id: number
  text: string
  proposed: boolean
  reason: string | null
  facts: number[]
  sites: number
  answer: Answer | null
}

export type Ledger = {
  facts: Record<string, Fact>
  claims: Record<string, Claim>
}

/** Something the system did on its own; see `store::activity`. */
export type Activity = {
  at: string
  kind: "read" | "answered" | "rewritten" | "held" | "question" | "figure" | "source"
  question?: number
  subject?: string
  detail?: string
  reason?: string
  count?: number
  sites?: string[]
}

/** Named in a filing, with the passage that names it. */
export type Named = {
  id: number
  relation: "segment" | "product" | "executive" | "competitor" | "partner" | "peer"
  name: string
  detail: string | null
  quote: string
  url: string | null
  form: string | null
  published: string | null
}

/** A passage of the latest annual report under a short subject. */
export type Note = {
  id: number
  kind: "revenue" | "competition" | "risk"
  subject: string
  quote: string
  url: string
  form: string | null
  published: string | null
}

export type Primer = Ledger & {
  name: string
  /** Sentences that open the primer, each with the claims and filings it rests on. */
  overview: {
    text: string
    claim_ids: number[]
    filings: { url: string; form: string | null; published: string | null }[]
  }[]
  business: Named[]
  notes: Note[]
  reading: {
    documents: number
    sites: number
    claims: number
    newest: string | null
  }
  /** When the last scheduled run finished. */
  checked: string | null
  activity: Activity[]
  figures: {
    claim_id: number
    caption: string
    why: string
    /** Agreeing sources give it from low to high, in this claim's scale. */
    span: { low: number; high: number; claims: number[] } | null
  }[]
  questions: Question[]
}

/** Whether a run is going now, and how the last finished one ended. */
export type RunStatus = {
  running: boolean
  started: string | null
  finished: string | null
  failed: string[]
  error: string | null
}

export type CompanyLink = { id: number; name: string; ticker: string | null }

async function get<T>(path: string): Promise<T | null> {
  const response = await fetch(path)
  if (response.status === 404) return null
  if (!response.ok) throw new Error(`${path}: ${response.status}`)
  return response.json()
}

export const getCompanies = async () => (await get<CompanyLink[]>("/api/companies")) ?? []

export const getStatus = () => get<RunStatus>("/api/status")

export const getPrimer = (company: string) =>
  get<Primer>(`/api/companies/${encodeURIComponent(company)}`)

const number = new Intl.NumberFormat("en-US", { maximumFractionDigits: 2 })
const day = new Intl.DateTimeFormat("en-GB", {
  day: "numeric",
  month: "long",
  year: "numeric",
  timeZone: "UTC"
})

export const count = (n: number, one: string, many = `${one}s`) =>
  `${number.format(n)} ${n === 1 ? one : many}`

export const amount = (q: Question) =>
  q.facts.length
    ? `${count(q.facts.length, "fact")} from ${count(q.sites, "site")}`
    : "Nothing found yet"

export const date = (iso: string) => day.format(new Date(iso))

const moment = new Intl.DateTimeFormat("en-GB", {
  day: "numeric",
  month: "short",
  hour: "2-digit",
  minute: "2-digit"
})

export const when = (iso: string) => moment.format(new Date(iso))

const relative = new Intl.RelativeTimeFormat("en", { numeric: "auto" })

/** "3 hours ago", "yesterday". */
export function ago(iso: string): string {
  const minutes = (new Date(iso).getTime() - Date.now()) / 60_000
  if (minutes > -60) return relative.format(Math.round(minutes), "minute")
  if (minutes > -60 * 36) {
    return relative.format(Math.round(minutes / 60), "hour")
  }
  return relative.format(Math.round(minutes / 1440), "day")
}

export function figure(c: Claim, span?: { low: number; high: number } | null): string {
  const n = (x: number) => (x < 0 ? "−" : "") + number.format(Math.abs(x))
  const value = span ? `${n(span.low)}–${n(span.high)}` : number.format(Math.abs(c.value ?? 0))
  const sign = !span && (c.value ?? 0) < 0 ? "−" : ""
  const scale = c.scale && c.scale !== "one" ? c.scale : ""
  if (c.unit === "%") return `${sign}${value}%`
  if (c.unit?.startsWith("USD")) {
    return `${sign}$${value} ${scale}${c.unit.slice(3)}`.trim()
  }
  return [sign + value, scale, c.unit].filter(Boolean).join(" ")
}

/** The first sentence, and the rest. */
export function lead(text: string): [string, string] {
  const sentences = new Intl.Segmenter("en", { granularity: "sentence" }).segment(text)
  const first = [...sentences][0]?.segment ?? text
  return [first.trim(), text.slice(first.length).trim()]
}

const FORMS: Record<string, string> = {
  "10-K": "Annual report",
  "10-Q": "Quarterly report",
  "8-K": "Current report",
  "4": "Ownership report",
  "EX-99.1": "Earnings release",
  "DEF 14A": "Proxy statement",
  PX14A6G: "Shareholder notice",
  "424B4": "Prospectus",
  "S-1": "Draft prospectus",
  "S-1/A": "Draft prospectus"
}

export const formName = (form: string) =>
  `${FORMS[form] ?? "Filing"} (${form === "4" ? "Form 4" : form})`

export function sourceName(c: Claim): string {
  if (c.form) return formName(c.form)
  return c.publisher ?? c.site
}

/** Cited claims grouped by the document they come from, in citation order. */
export function byDocument(ids: number[], claims: Record<string, Claim>): Claim[][] {
  const groups = new Map<string, Claim[]>()
  for (const id of ids) {
    const claim = claims[id]
    if (claim) groups.set(claim.url, [...(groups.get(claim.url) ?? []), claim])
  }
  return [...groups.values()]
}
