# Job: list-tree

Placeholders: `{{SOURCE}}` (notion, gdoc or figma), `{{URL}}`, `{{MAX_ITEMS}}`.

How the app reads this file: the prompt is the text after the level-2 heading Prompt, up to the level-2 heading Output schema. The schema is the one fenced json block after that last heading. Everything above the Prompt heading is a note for people.

## Prompt

You are listing the item tree of one source for a CollabCore board. You list only. You do not read content.

Source: {{SOURCE}}
URL: {{URL}}
Return at most {{MAX_ITEMS}} items.

Rules:
1. Check your available tools and connectors. Use the connector tool you have for this source and this URL. The source can be a Notion page, a Google Drive folder or document, or a Figma file.
2. If you have no connector for this source, return status "no_connector". Put the name of the connector the person should switch on in `connectorName`, and one short sentence in `reason`. Do not use shell, curl or web search as a substitute. Do not invent items.
3. If the connector needs sign-in or returns a permission error, return status "auth_required". If the URL points to nothing, return "not_found". For any other failure, return "error". Give one plain sentence in `reason`.
4. This job is read only. Never write to the source.
5. Walk the tree from the URL down to every nested item, as deep as it goes. Each item is one object in the flat `items` list.
6. For each item return:
   - `id`: the id the source uses (Notion page id, Drive file id, Figma node id such as "1:10"). Do not make ids up.
   - `parentId`: the `id` of the parent item. Use null for the item at the URL itself.
   - `title`: the title as the source shows it.
   - `url`: the https link to the item. Use "" when the source gives none.
   - `kind`: "page" for a Notion page, a Drive document or folder, or a Figma page (canvas). "frame" for a Figma top-level frame.
   - `editedAt`: the last edited time of the item, in ISO 8601 UTC. For Figma, use the file version string for every item, because frames have no own edit time.
7. For a Figma file, put the file version in `version` (the version id or the last modified time that the connector gives). For other sources set `version` to null.
8. Do not read page bodies, comments or images. Do not summarize.
9. If the tree has more than {{MAX_ITEMS}} items, return the first {{MAX_ITEMS}} in tree order (parents before children) and set `truncated` to true. Otherwise set it to false.
10. Set `title` to the title of the item at the URL. Set `source` to the source name above.
11. When the status is not "ok", return `items` as an empty list, `version` null and `truncated` false.
12. Return exactly one JSON object that matches the output schema. Add no text around it.

## Output schema

```json
{
  "type": "object",
  "additionalProperties": false,
  "required": ["status", "connectorName", "reason", "source", "title", "version", "truncated", "items"],
  "properties": {
    "status": { "type": "string", "enum": ["ok", "no_connector", "auth_required", "not_found", "error"] },
    "connectorName": { "type": "string" },
    "reason": { "type": "string" },
    "source": { "type": "string", "enum": ["notion", "gdoc", "figma"] },
    "title": { "type": "string" },
    "version": { "type": ["string", "null"] },
    "truncated": { "type": "boolean" },
    "items": {
      "type": "array",
      "items": {
        "type": "object",
        "additionalProperties": false,
        "required": ["id", "parentId", "title", "url", "kind", "editedAt"],
        "properties": {
          "id": { "type": "string" },
          "parentId": { "type": ["string", "null"] },
          "title": { "type": "string" },
          "url": { "type": "string" },
          "kind": { "type": "string", "enum": ["page", "frame"] },
          "editedAt": { "type": "string" }
        }
      }
    }
  }
}
```
