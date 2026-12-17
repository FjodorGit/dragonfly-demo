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
export type Fact = { statement: string; claim_ids: number[]; sites: number; own_report: boolean }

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

export type Ledger = { facts: Record<string, Fact>; claims: Record<string, Claim> }

export type Primer = Ledger & {
  name: string
  reading: { documents: number; sites: number; claims: number; newest: string | null }
  figures: { claim_id: number; caption: string; why: string }[]
  questions: Question[]
}

export type CompanyLink = { id: number; name: string; ticker: string | null }

async function get<T>(path: string): Promise<T | null> {
  const response = await fetch(path)
  if (response.status === 404) return null
  if (!response.ok) throw new Error(`${path}: ${response.status}`)
  return response.json()
}

export const getCompanies = async () => (await get<CompanyLink[]>("/api/companies")) ?? []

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

export function figure(c: Claim): string {
  const value = number.format(Math.abs(c.value ?? 0))
  const sign = (c.value ?? 0) < 0 ? "−" : ""
  const scale = c.scale && c.scale !== "one" ? c.scale : ""
  if (c.unit === "%") return `${sign}${value}%`
  if (c.unit?.startsWith("USD")) return `${sign}$${value} ${scale}${c.unit.slice(3)}`.trim()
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
  "EX-99.1": "Earnings release",
  "DEF 14A": "Proxy statement",
  PX14A6G: "Shareholder notice",
  "424B4": "Prospectus",
  "S-1": "Draft prospectus",
  "S-1/A": "Draft prospectus"
}

export function sourceName(c: Claim): string {
  if (c.form) return `${FORMS[c.form] ?? "Filing"} (${c.form})`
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
