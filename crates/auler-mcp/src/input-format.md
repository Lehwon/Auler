# Auler input format `auler.input.v1`

Use the active `term` from `auler_get_input_schema`. Start with `{"schema":"auler.input.v1","term":{"year":2027,"season":"1"}}` and add the relevant collections. The season is `1`, `summer`, `2`, or `winter`. Save the `reference_revision` returned by the schema or validation tool for submission.

Use strings for course, section, instructor, group, equipment, room and period codes. Preserve leading zeros, including `"01"`. Use the exact case from the source. A number in a code field requires review because it may have lost leading zeros. Unrecognized fields are reported with the field path.

Attach `source` to a row as `{"file":"source.xlsx","sheet":"Classes","row":9,"column":"B"}`. Each field is optional. Rows are one-based. For data assembled from several cells, use the document's `locations` object with a field path such as `sections[0].instructors[0].name` as the key and a source object as the value. Diagnostics look for the exact recorded location and then its nearest recorded parent. A row source takes precedence over a collection-wide location.

| Collection | Required fields in each row | Optional fields |
| --- | --- | --- |
| `courses` | `code`, `name` | `source` |
| `instructors` | `code`, `name` | `department`, `source` |
| `groups` | `code`, `name` | `grade`, `track`, `source` |
| `equipment` | `code`, `name`, `scope` (`per_person` or `per_room`) | `source` |
| `rooms` | `building`, `number`, `kind` (`lecture`, `lab`, `seminar`, `other`), `total_seats` | `department`, `available_seats`, `equipment`, `shared`, `schedule_checked`, `schedule_term`, `info_source`, `source` |
| `sections` | `course`, `section`, `enrollment`, `kind` (`lecture`, `lab`, `mixed`), `weekly_periods` | `instructors`, `groups`, `provisional`, `room_kind`, `split`, `part_requirements`, `equipment`, `source` |
| `constraints` | `target`, `status` (`confirmed` or `pending`) | `key`, `rule`, `strength`, `weight`, `from`, `until`, `text`, `confirmed_by`, `note`, `source` |
| `placements` | `course`, `section`, `day`, `start_period` | `part`, `room`, `locked`, `source` |
| `unresolved` | `what`, `text`, `reason` | `source` |

## Semester and rooms

- The optional `setup` object has `days` (`mon` through `sun`) and `periods`. A period is `{label, start, end}` with `HH:MM` times, ordered without overlap. `breaks` uses the same records and fits in gaps. `start` and `end` use `YYYY-MM-DD`. Optional `rules` has `required_course_overlap` (`hard` or `soft`), `block_may_cross_break` (boolean), and `room_turnaround_minutes` (integer).
- A room's `equipment` is an array of `{code, owned}` records with optional `available`, `inspection_from`, and `inspection_until`. Quantities are integers. `available` defaults to `owned`, and `available_seats` defaults to `total_seats`. Dates use `YYYY-MM-DD`. A shared room needs both the date `schedule_checked` and its explicitly verified `schedule_term`, for example `2027-1`. Set the term only when the source confirms which semester the schedule covers. A date alone leaves the room awaiting verification.
- Refer to rooms with `{building, number}` or `{text}`. Keep an ambiguous room number in an unresolved row. A building cannot be inferred from a number alone.

## Sections and constraints

- A section is keyed by `{course, section}`. Its `split` is an array of consecutive-period counts with the sum equal to `weekly_periods`. Without a split it forms a single block. The `instructors` array accepts `{code}` or `{name}`. Use codes when known. People with the same name require review. `groups` contains `{group, required}` records, and `equipment` contains `{code, quantity}` records.
- A section's optional `part_requirements` contains one row per overridden meeting, such as `{"part":2,"room_kind":"lab","instructors":[{"code":"P02"}],"equipment":[{"code":"PC","quantity":1}]}`. Use a unique one-based split index. Omitted fields inherit the section setting. An empty instructors or equipment list clears that requirement for that meeting.
- A constraint's `target` uses exactly one of `instructor`, `section`, `group`, or `room`. Instructor and room references use the same shapes as above. A section reference is `{course, section}`, and a group reference is its code. A known rule uses `{kind:"avoid_times",windows:[...]}`. A window supplies `day` and either `first_period` plus optional `last_period` (inclusive), or `start` and `end` (start inclusive and end exclusive).
- A `confirmed` constraint needs a rule and a `strength` of `hard` or `soft`. A soft `weight` is 1–10 and defaults to 1. Use `pending` and preserve `text` when the request is ambiguous. `from` and `until` optionally specify dates. Omit them to use the semester boundaries. Pending conditions require interpretation before they are used for scheduling.
- A placement's `part` is a one-based index into the section's split and defaults to 1. `start_period` is a period label. Preserve any known room or lock explicitly.

## Review

Use validation when permitted. Diagnostics identify fields and source cells. Keep unresolved rows with their original wording and the reason for uncertainty. A submission uses a unique `request_id`, an unchanged reference revision, the document, and a short summary. Retry the same submission with the same values. Use a new ID for changed input. The review inbox is where a person decides what to apply.
