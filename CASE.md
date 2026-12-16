# Case 1 · 72 hours: Get an investor up to speed on Microsoft, and keep them there

Your customer is a **portfolio manager at a fundamental equity fund** that picks individual stocks and holds them for years. On Monday they start work on Microsoft with one hour to get up to speed, then go back to thirty other companies. They have already seen the headlines, the bank reports and what a chatbot says.

**Build a system that gives them a *primer* and keeps following Microsoft for them.** You have **72 hours** from when you get your OpenAI key, which has $100 on it. How you solve it and what other tools you use are up to you.

## What a primer is

What an investor reads before deciding whether to spend weeks on a company. It explains how the business makes money, who runs it, who it competes with and what could break it. Most of all, it takes on **the big open questions**. It does not say buy or sell.

For Microsoft, these are three of the big questions:

- If AI agents do the work, what happens to software sold per user, and how big a threat is Anthropic to Office and GitHub?
- How much of Microsoft's backlog (contracts signed but not yet delivered) and Azure's growth depends on OpenAI, and what happens if OpenAI gets into trouble?
- If Anthropic beats OpenAI, what leverage does Microsoft have left? Google has its own chips and its own leading models. Microsoft's are far less proven.

Answer them with **evidence for and against**, and add the ones we missed.

## 1. Find and maintain the sources

The system starts from the company's name, **finds its own sources**, keeps looking for better ones and replaces any that go quiet or break. **A hand-picked list does not count.** Go well beyond filings and earnings calls, for example to Substacks, newsletters, X, podcasts, engineering blogs and job postings.

## 2. Extract and store

From the documents, extract the numbers and claims that matter, each **linked to its source**, and store them in **any database you like**. Keep the history when a number is revised, and prove that you can delete the database and restore it.

## 3. Build the tools

A few agents (or a swarm!) write the primer from that database, through tools you build. **We care how you design them**: what each tool does, its limits, and what it says when data is missing or old. Hide an instruction inside a document and show us that your agents ignore it. Plus points if your system tracks how the agents behave and uses that to improve them on its own.

## 4. Present it

Present the primer the way this customer would want it. We want to see your taste.

## 5. Automate it

**Set up routines that run on a schedule**, with nobody pressing a button, until we meet. They look for new sources, pull in new documents, update the primer when something changes, and say what changed and why it matters. Run them in the cloud (a free tier is fine). When a step fails, you get an alert.

## The critical part

> Your system has to make three decisions on its own: **which sources to trust, what to believe when they disagree, and what the customer needs to know**. There is no standard answer. Build your own way of making them and **score it against answers you worked out yourself**. Show us where it was wrong.

## What we judge

AI can write most of the code, and you should let it. We care about **the engineering and critical thinking you do yourself, and your pace**:

- How your system makes those three decisions, and how you know that works.
- Whether the numbers are right, the tools are well made, and the routines kept running while nobody was watching.
- What the customer sees first, what you left out, and whether they would open it again tomorrow.
- How you use the newest models, research and methods: why you picked each one, and what you tried and dropped.

## What you send us

Send us the repo, and links to the primer and the sources your system chose. Running the application locally is fine; you can share your screen during the presentation. Add a short report *written by you* on how it works, what a run costs, what you left out and why, and what you changed after using it yourself.

## When we meet

We have 60 minutes. You show us the system running and make one change we ask for, live, with AI if you like. Then we switch off one of its sources and give it another company's name to see what it does. **The last part is without AI.** You defend one decision your system made and the code behind it, then tell us what breaks if we change a requirement.

If anything is unclear, ask us: berat@dragonflyalpha.com, ece@dragonflyalpha.com
