# Record formats and caps

The CollabCore room checks every record that ingest writes. It rejects a malformed record and tells the sender which field is bad. It keeps nothing of a rejected record. The checks are in `service/src/ingest-schema.ts`.

The jobs return job output (the shapes in each job file). The app turns job output into room records: it adds `ingested` (who, which model, when), the ids, and the content id and hash of any raw copy. The agent never writes `ingested`, `contentId`, `hash` or room ids.

## Rules for every record

- Every key must be present. No extra key is allowed.
- A URL is empty (`""`) or an https URL of at most 2,048 characters, with no spaces or control characters.
- A time is an ISO 8601 UTC string. `at` is at most 40 characters.
- An id is a non-empty string of at most 200 characters.
- Caps count characters, not bytes. The app trims a field at its cap before it sends it. The agent must also stay inside the caps.
- The whole structured answer of one job is at most 200,000 characters.

## Map item (from `list-tree`, `read-items`, `describe-frames`)

| Field | Type | Cap or rule |
|---|---|---|
| `id` | string | id from the source |
| `parentId` | string or null | id of the parent item |
| `title` | string | 200 characters |
| `url` | string | empty or https |
| `kind` | `page`, `frame` or `attachment` | |
| `summary` | string | 400 characters |
| `editedAt` | string | 200 characters. Source edit time, or the Figma file version |
| `contracts` | string list | 100 entries, 1 to 160 characters each |
| `contentId` | string or null | set by the app, `[A-Za-z0-9_-]`, 1 to 128 characters |
| `hash` | string or null | set by the app, 64 hex characters (sha-256) |
| `duplicateOf` | string or null | set by the app from `duplicateHints` |
| `ingested` | `{by, model, at}` | set by the app. `model` is 1 to 100 characters |

Map caps: 400 items per map, 60 items per write. Attachments (`kind` = `attachment`) are items too.

### Contract names

- Spec or OpenAPI page: `POST /quotes` for an endpoint, `POST /quotes > amount` for a request or response field.
- Figma frame: `input: Vehicle year`, `select: Cover type`. Kinds: input, select, checkbox, radio, toggle, textarea, date, upload.
- Sorted in plain byte order, no duplicates. The room compares sets of names and never reads page content. A different set is a contract change. Anything else is a heads-up.

## Ledger item (from `collect-asks` and `link-answers`)

| Field | Type | Cap or rule |
|---|---|---|
| `id` | string | |
| `ask` | proof | see below |
| `state` | `open`, `answered`, `superseded`, `confirmed` | the client cannot write `confirmed` |
| `flags` | list | no repeats. Allowed: orphaned, conflict, mismatch, ambiguous, no-owner, duplicate, reversed, partial |
| `candidates` | id list | 100 entries. Asks that an ambiguous answer could mean |
| `ownerId` | string or null | |
| `ownerLeft` | string or null | the member who owned it and left the board; set by the room only |
| `raisedBy` | string | 200 characters |
| `answer` | proof plus `why`, `sure`, `left`, or null | `why` 2,000 characters, `sure` true or false. `sure` false shows as "possibly answered". `left` 2,000 characters: the part still open after a partial answer, else "" |
| `regionId` | string or null | |
| `scope` | id list | 100 entries |
| `closedInSource` | boolean | |
| `decisionId` | string or null | set with flag `reversed` |
| `ingested` | `{by, model, at}` | set by the app |

Ledger caps: 40 items per write.

### Proof (the ask and the answer)

| Field | Type | Cap or rule |
|---|---|---|
| `quote` | string | 1,200 characters, exact |
| `author` | string | 200 characters |
| `at` | string | 40 characters |
| `url` | string | empty or https. Deep link to the comment, block or message |
| `source` | `figma`, `notion`, `email`, `file`, `manual`, `linear` | `linear`: a ticket that disagrees with the design, set by the app |
| `attachment` | `{url, text, summary}` or null | `text` 4,000 characters, `summary` 400 characters, `url` empty or https |
| `frameId` | string or null | id of the frame item |
| `crop` | string or null | content id of a cropped image, set by the app |

## Where each job output goes

| Job | Output | Becomes |
|---|---|---|
| `list-tree` | `items` (id, parentId, title, url, kind, editedAt), `version` | map items (without summary and contracts yet) and the map version |
| `read-items` | `summary`, `contracts`, `rawText`, `duplicateHints`, `attachments` | map item fields, the raw copy (`contentId`, `hash`), `duplicateOf`, and attachment map items |
| `describe-frames` | `summary`, `contracts`, `imageUrl` or `imagePath` | frame item fields and the frame image copy |
| `collect-asks` | `asks`, `messages` | `ask` proofs of ledger items, and the list of candidate messages |
| `link-answers` | `links` | `answer`, `state`, `flags`, `candidates`, `decisionId` of ledger items |

## Status values

`ok`, `no_connector`, `auth_required`, `not_found`, `error`. Any status other than `ok` comes with a short `reason`. A job never returns made-up content to avoid a failure status.
