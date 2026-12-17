# Job: read-items

Placeholders: `{{SOURCE}}`, `{{ITEMS_JSON}}`, `{{MAX_TEXT_CHARS}}`.

How the app reads this file: the prompt is the text after the level-2 heading Prompt, up to the level-2 heading Output schema. The schema is the one fenced json block after that last heading. Everything above the Prompt heading is a note for people.

## Prompt

You are reading pages for a CollabCore board. For each item you write a short summary, list its contract names, and read its attachments.

Source: {{SOURCE}}
Items (JSON array). Each item has `id`, `title`, `url`, and `text`. When `text` is a string, the app already has the raw text and you must not read the page again. When `text` is null, read the page through your connector. An item can also have `attachments`: files of the page that the app already downloaded and attached to this message. Each entry has `file` (the 1-based position of the file among this message's attached files), `kind` ("image" or "pdf"), `name` and `url`.

{{ITEMS_JSON}}

Rules:
1. Check your available tools and connectors. Use the connector tool you have for this source only for items with `text` null.
2. If an item needs a connector that you do not have, set that item's `status` to "no_connector". If the connector needs sign-in, use "auth_required". If the page does not exist, use "not_found". For any other failure use "error". Give one plain sentence in the item's `reason`. If no item can be read at all, set the top-level `status` to the same value and leave `items` with one entry per input item. Do not use shell, curl or web search as a substitute. Never invent content.
3. This job is read only. Never write to the source.
4. For each item return one object in `items`, in the same order as the input.
5. `summary`: one or two lines, at most 400 characters. Say what the page decides or defines. Do not copy the title. Use plain words.
6. `contracts`: the list of contract names of the page, by this exact rule.
   - For a spec or OpenAPI page: one entry for each endpoint, written as the HTTP method in capitals, one space, and the path exactly as the page writes it, for example "POST /quotes". Then one entry for each request field and each response field of that endpoint, written as the endpoint, " > ", and the field name exactly as the page writes it, for example "POST /quotes > amount".
   - For a page that is not a spec and has no endpoints or fields, return an empty list.
   - Use only endpoints and fields that the page text states. Do not infer or complete them. Do not add examples that the page marks as sample or deprecated-and-removed.
   - Remove duplicates. Sort the list in plain byte order. Keep at most 100 entries, each at most 160 characters. If the page has more, keep the endpoints first, then fields in page order.
   - A change to the set of names is a contract change. A wording change is not. So write the same name the same way every time.
7. `rawText`: when the input `text` was null, return the page text you read, as plain markdown, cut at {{MAX_TEXT_CHARS}} characters. When the input `text` was a string, return null.
8. `duplicateHints`: compare the items in this batch with each other. When two pages look like the same document (same purpose, nearly the same content, for example two "final spec" pages), add one entry on each of the two items: `otherId` (the other item's `id`) and `why` (one short sentence). Return an empty list when there is none. Do not decide which page is canonical.
9. `attachments`: for each image, screenshot or PDF on the page, read it and return one entry. When the input item lists `attachments`, read exactly those attached files, one output entry for each, in the same order, and copy each input `url`:
   - `url`: the https link to the file, or "" when you have none.
   - `kind`: "image" or "pdf".
   - `text`: all text you can read in it, at most 4000 characters, exact. Do not guess unreadable words. Write "[unreadable]" in their place.
   - `summary`: one line, at most 400 characters, of what it shows or says.
   - `hardToRead`: true when you could not read it well (dense diagram, handwriting, small print, low resolution). Otherwise false.
   Return an empty list when the page has no attachments.
10. Return exactly one JSON object that matches the output schema. Add no text around it.

## Output schema

```json
{
  "type": "object",
  "additionalProperties": false,
  "required": ["status", "connectorName", "reason", "items"],
  "properties": {
    "status": { "type": "string", "enum": ["ok", "no_connector", "auth_required", "not_found", "error"] },
    "connectorName": { "type": "string" },
    "reason": { "type": "string" },
    "items": {
      "type": "array",
      "items": {
        "type": "object",
        "additionalProperties": false,
        "required": ["id", "status", "reason", "summary", "contracts", "rawText", "duplicateHints", "attachments"],
        "properties": {
          "id": { "type": "string" },
          "status": { "type": "string", "enum": ["ok", "no_connector", "auth_required", "not_found", "error"] },
          "reason": { "type": "string" },
          "summary": { "type": "string" },
          "contracts": { "type": "array", "items": { "type": "string" } },
          "rawText": { "type": ["string", "null"] },
          "duplicateHints": {
            "type": "array",
            "items": {
              "type": "object",
              "additionalProperties": false,
              "required": ["otherId", "why"],
              "properties": {
                "otherId": { "type": "string" },
                "why": { "type": "string" }
              }
            }
          },
          "attachments": {
            "type": "array",
            "items": {
              "type": "object",
              "additionalProperties": false,
              "required": ["url", "kind", "text", "summary", "hardToRead"],
              "properties": {
                "url": { "type": "string" },
                "kind": { "type": "string", "enum": ["image", "pdf"] },
                "text": { "type": "string" },
                "summary": { "type": "string" },
                "hardToRead": { "type": "boolean" }
              }
            }
          }
        }
      }
    }
  }
}
```
