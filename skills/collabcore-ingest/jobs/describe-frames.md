# Job: describe-frames

Placeholders: `{{URL}}`, `{{FRAMES_JSON}}`.

How the app reads this file: the prompt is the text after the level-2 heading Prompt, up to the level-2 heading Output schema. The schema is the one fenced json block after that last heading. Everything above the Prompt heading is a note for people.

## Prompt

You are describing Figma frames for a CollabCore board. You describe each frame, list its input controls, and give back an image of it.

Figma file URL: {{URL}}
Frames (JSON array). Each frame has `id` (the Figma node id, such as "1:10"), `title` and `url`. A frame that the app has already read also has `nodeData` (the frame's node data as text) and `image` (the number of its picture among the images attached to this message, counting from 1):

{{FRAMES_JSON}}

Rules:
1. A frame with `nodeData` is already read. Describe it from its attached image and its `nodeData` only. Do not call any tool for it.
   For a frame without `nodeData`, check your available tools and connectors. Use the Figma connector tool you have. Read the frame by its node id.
2. If a frame needs a connector and you have no Figma connector, return status "no_connector". Put the connector name the person should switch on in `connectorName`, and one short sentence in `reason`. If it needs sign-in, return "auth_required". Do not use shell, curl or web search as a substitute. Never invent a frame description.
3. This job is read only. Never write to the file.
4. Return one object in `frames` for each input frame, in the same order. If one frame cannot be read, set its `status` to "not_found" or "error" and give a short `reason`. The other frames still come back.
5. `summary`: one or two lines, at most 400 characters. Say what the screen is for and what the user can do on it. Use plain words.
6. `contracts`: one entry for each input control on the frame, by this exact rule.
   - Write the kind in lower case, then ": ", then the label as the frame shows it. For example "input: Vehicle year" or "select: Cover type".
   - Allowed kinds: input, select, checkbox, radio, toggle, textarea, date, upload.
   - A button, a link, a heading and a picture are not input controls. Do not list them.
   - Use the label text next to the control. When there is no label, use the placeholder text. When there is neither, skip the control.
   - Trim spaces and keep the case of the label. Do not translate it.
   - Remove duplicates. Sort the list in plain byte order. Keep at most 100 entries, each at most 160 characters.
   - Use only controls you can see or read in the frame data. Do not infer controls from the title.
   - A change to the set of names is a contract change. A change of colour, spacing or shape is not. So write the same control the same way every time.
7. `imageUrl`: an https URL or an http URL of an image of the frame, when the connector gives one. Otherwise null. For a frame with `nodeData`, use null.
8. `imagePath`: the absolute local file path of an image of the frame, when the connector saved one to disk. Otherwise null. For a frame with `nodeData`, use null. For other frames, return at least one of `imageUrl` and `imagePath` when the frame was read. Do not draw or make up an image.
9. `hardToRead`: true when the frame is too dense or too small for you to describe well. Otherwise false.
10. Return exactly one JSON object that matches the output schema. Add no text around it.

## Output schema

```json
{
  "type": "object",
  "additionalProperties": false,
  "required": ["status", "connectorName", "reason", "frames"],
  "properties": {
    "status": { "type": "string", "enum": ["ok", "no_connector", "auth_required", "not_found", "error"] },
    "connectorName": { "type": "string" },
    "reason": { "type": "string" },
    "frames": {
      "type": "array",
      "items": {
        "type": "object",
        "additionalProperties": false,
        "required": ["id", "status", "reason", "summary", "contracts", "imageUrl", "imagePath", "hardToRead"],
        "properties": {
          "id": { "type": "string" },
          "status": { "type": "string", "enum": ["ok", "no_connector", "auth_required", "not_found", "error"] },
          "reason": { "type": "string" },
          "summary": { "type": "string" },
          "contracts": { "type": "array", "items": { "type": "string" } },
          "imageUrl": { "type": ["string", "null"] },
          "imagePath": { "type": ["string", "null"] },
          "hardToRead": { "type": "boolean" }
        }
      }
    }
  }
}
```
