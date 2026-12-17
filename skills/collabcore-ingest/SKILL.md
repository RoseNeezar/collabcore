---
name: collabcore-ingest
description: Read product context (Notion pages, Google Docs or Drive folders, Figma files and comments, pasted email threads) with your own connectors and return it as fixed JSON records for a CollabCore board. Use when a CollabCore helper thread or a person asks you to list, summarize, describe or link context for a board.
---

# CollabCore ingest

CollabCore holds no source keys and no model keys. You do the model steps with your own AI and your own connectors. The CollabCore app does the plain code: crawling, diffing by edit time, ordering, and change detection. The CollabCore room checks every record and rejects a bad one.

## How to run a job

1. Open the job file in `jobs/` that matches the task. There are five jobs: `list-tree`, `read-items`, `describe-frames`, `collect-asks`, `link-answers`.
2. Read the text under `## Prompt`. Replace nothing yourself when the app already filled the `{{...}}` values. If a value is still a `{{...}}` marker, return status `error` with a short reason.
3. Do the job. Use the connector tool you have for the source. Check your available tools first.
4. Return exactly one JSON object that matches the schema under `## Output schema`. Send it as structured output when the thread gives you a way to do it. Do not wrap it in markdown. Do not add text around it.

## Rules for every job

- Read only. Never write, comment, resolve, reply, move or delete anything in a source.
- Never invent content. Return only what a connector tool returned in this run.
- If you have no connector for the source, return status `no_connector`. Name the connector the person should switch on in `connectorName`. Do not use shell, curl or web search as a substitute.
- If the connector asks for sign-in or returns a permission error, return status `auth_required`.
- If the item does not exist, return `not_found`. For any other failure, return `error` with one plain sentence in `reason`.
- Keep every quote exact, character for character. Do not fix spelling. Do not shorten with "...". If a quote is too long for its cap, cut it at the cap.
- Keep every cap in `schema.md`. The room rejects a record that is over a cap.
- Use ISO 8601 UTC for times (`2026-12-09T10:15:00Z`). Leave a field empty or null when the source does not give it. Do not guess it.
- The whole answer must be at most 200,000 characters. Return fewer items and set `truncated` or a smaller list before you go over.

## Which model to use

- Use a cheap, fast model for the bulk pass: summaries, contract names, comment lists.
- Use a stronger model for dense diagrams, handwriting, small print in screenshots, and hard link decisions. The job output has a flag for this (`hardToRead`). The person who runs the job may rerun those items on a stronger model.

## Files

- `schema.md`: the record formats and caps.
- `jobs/list-tree.md`, `jobs/read-items.md`, `jobs/describe-frames.md`, `jobs/collect-asks.md`, `jobs/link-answers.md`: one prompt and one output schema each.
