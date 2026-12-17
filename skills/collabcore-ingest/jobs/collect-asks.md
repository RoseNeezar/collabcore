# Job: collect-asks

Placeholders: `{{SOURCE}}` (figma, notion, email, or messages when the app already read every message), `{{URL}}`, `{{MESSAGES_JSON}}`, `{{TODAY}}`.

How the app reads this file: the prompt is the text after the level-2 heading Prompt, up to the level-2 heading Output schema. The schema is the one fenced json block after that last heading. Everything above the Prompt heading is a note for people.

## Prompt

You are collecting the open questions and requests of one source for the CollabCore decision ledger. You also return every message, because a later message can answer an earlier ask.

Today: {{TODAY}}
Source: {{SOURCE}}
URL: {{URL}}
Messages already read by the app (JSON array; "[]" when you must read the source yourself). Each message has `id`, `source`, `from` (same as `author`), `at`, `url`, `frameId`, `replyToId`, `subject`, `text` and `attachments` (each with `id`, `name`, a local `path` and `type`). Each image attachment is also attached to this conversation under the same `name`. A message with many images can come back in a later job with its other attachments; read the attachments listed here:

{{MESSAGES_JSON}}

Rules:
1. For source "figma", read all comments and replies of the Figma file at the URL through your Figma connector. For source "notion", read all comments of the Notion page at the URL through your Notion connector. For source "email", use only the messages above and read each attachment from its local `path` with your file tools. For source "messages", use only the messages above: the app already read them from Figma, Notion and email, so use no connector, and copy each message's `id`, `author`, `at`, `url`, `source` and `frameId` exactly as given. Read each image attachment from the image attached to this conversation, and a PDF from its local `path`. Do not look for other messages.
2. If you have no connector for the source, return status "no_connector". Put the connector name the person should switch on in `connectorName`, and one short sentence in `reason`. If it needs sign-in, return "auth_required". If the file or page does not exist, return "not_found". For any other failure, return "error". Do not use shell, curl or web search as a substitute. Never invent a comment or an ask. When the status is not "ok", return empty `asks` and `messages`.
3. This job is read only. Never reply to, resolve, edit or delete anything in the source.
4. `messages`: one entry for every comment, reply or email message. Do not skip a message because it has no question. Order them by `at`, newest first.
   - `id`: the id the source gives the comment or message. Do not make ids up.
   - `quote`: the exact text of the message, at most 1200 characters. For an email, give only the new text the sender wrote, not the quoted older mail below it. Cut at the cap when it is longer. Do not fix spelling and do not shorten with "...".
   - `author`: the name or handle the source shows. For an email, the sender's name, or the address when there is no name.
   - `at`: the time of the message in ISO 8601 UTC.
   - `url`: the https deep link to the comment, block or message when the source or connector gives one. Otherwise "". Do not build a link you are not sure of.
   - `source`: the source name above.
   - `frameId`: for Figma, the node id of the frame that the comment is pinned to, as in `1:10`. For others, null.
   - `replyToId`: the `id` of the message this one answers in the thread, or null.
   - `attachments`: one entry for every attachment listed on the message, in the same order. Read each image, screenshot or PDF and return `id` (the attachment's `id`, copied exactly), `url` (https link or ""), `text` (all text you can read, at most 4000 characters, exact; write "[unreadable]" for words you cannot read) and `summary` (one line, at most 400 characters). An empty list when the message has no attachment. For a message from a source you read yourself, use the attachment's file name as `id`.
5. `asks`: one entry for each question or request that a person still needs to answer or do. Use these tests:
   - A question mark, or "can you", "could you", "should we", "do we", "please confirm", "please add", "need to know" or a plain request counts.
   - Thanks, status news, agreement and statements do not count.
   - A message with two questions gives two asks. Give the second one the id of the message plus "#2".
   - A short note that only says who should answer or how ("Ask legal.", "cc Priya", "Please check") belongs to the question before it. Put it in that question's quote; it is not an ask of its own.
   - A question that a later message in the same thread already answers is still an ask. Another job links the answer.
   - Each ask has these fields. `id`, `author`, `at`, `url`, `source` and `frameId` follow the rules of messages above, and are the values of the message the ask came from.
   - `quote`: the exact words of the question or request. Only the sentence or sentences of the ask, at most 1200 characters.
   - `pin`: for a Figma comment pinned to a place on a frame, the position as fractions of the frame size: `x` is the pin's horizontal offset divided by the frame width, `y` is the vertical offset divided by the frame height, each from 0 to 1. Use null when the comment has no pin or you cannot get the frame size.
   - `attachment`: when the ask is inside an attachment, the reading of that attachment (`url`, `text`, `summary` as for messages). Otherwise null.
   - `closedInSource`: true when the source marks the comment thread as resolved. Figma and Notion have this. For email use false. When you cannot tell, use false.
   - `threadId`: the `id` of the first message of the thread that the ask is in. Use the ask's own message id when it starts the thread.
6. Return exactly one JSON object that matches the output schema. Add no text around it.

## Output schema

```json
{
  "type": "object",
  "additionalProperties": false,
  "required": ["status", "connectorName", "reason", "asks", "messages"],
  "properties": {
    "status": { "type": "string", "enum": ["ok", "no_connector", "auth_required", "not_found", "error"] },
    "connectorName": { "type": "string" },
    "reason": { "type": "string" },
    "asks": {
      "type": "array",
      "items": {
        "type": "object",
        "additionalProperties": false,
        "required": ["id", "quote", "author", "at", "url", "source", "frameId", "pin", "attachment", "closedInSource", "threadId"],
        "properties": {
          "id": { "type": "string" },
          "quote": { "type": "string" },
          "author": { "type": "string" },
          "at": { "type": "string" },
          "url": { "type": "string" },
          "source": { "type": "string", "enum": ["figma", "notion", "email"] },
          "frameId": { "type": ["string", "null"] },
          "pin": {
            "type": ["object", "null"],
            "additionalProperties": false,
            "required": ["x", "y"],
            "properties": {
              "x": { "type": "number" },
              "y": { "type": "number" }
            }
          },
          "attachment": {
            "type": ["object", "null"],
            "additionalProperties": false,
            "required": ["url", "text", "summary"],
            "properties": {
              "url": { "type": "string" },
              "text": { "type": "string" },
              "summary": { "type": "string" }
            }
          },
          "closedInSource": { "type": "boolean" },
          "threadId": { "type": "string" }
        }
      }
    },
    "messages": {
      "type": "array",
      "items": {
        "type": "object",
        "additionalProperties": false,
        "required": ["id", "quote", "author", "at", "url", "source", "frameId", "replyToId", "attachments"],
        "properties": {
          "id": { "type": "string" },
          "quote": { "type": "string" },
          "author": { "type": "string" },
          "at": { "type": "string" },
          "url": { "type": "string" },
          "source": { "type": "string", "enum": ["figma", "notion", "email"] },
          "frameId": { "type": ["string", "null"] },
          "replyToId": { "type": ["string", "null"] },
          "attachments": {
            "type": "array",
            "items": {
              "type": "object",
              "additionalProperties": false,
              "required": ["id", "url", "text", "summary"],
              "properties": {
                "id": { "type": "string" },
                "url": { "type": "string" },
                "text": { "type": "string" },
                "summary": { "type": "string" }
              }
            }
          }
        }
      }
    }
  }
}
```
