# CLI quick reference (English)

A short reference for the `omabot` command line: checking status, reading tasks
and questions, opening the quick chat, and reporting on campaigns. It does not repeat the installation
steps; for those, see [docs/quick-start.en.md](quick-start.en.md).

**Language note.** The messages the CLI prints are in Spanish. Command names are
typed exactly as shown below; some are English words (`status`, `say`, `tasks`,
`questions`, `answer`) and some are Spanish (`bandeja`, `rapido`).

Run `omabot help` for the full list. For one command, use `omabot <command> --help`,
for example `omabot say --help`.

> **Status:** there is no published release. The commands below are read from
> the source in `crates/omabot-cli/src/`. The CLI talks to the daemon, so
> `omabot status` needs `omabotd` running.

## Check status

```sh
omabot status
```

Prints one line with the daemon version, uptime, number of bots and channels,
and the default engine, for example
`omabotd … · protocolo v… · activo … · N bots · N canales · motor por defecto: …`.
It then lists the connected clients (`N clientes conectados:`).

## Talk to Coordi

```sh
omabot say "Resume las notas de hoy en tres puntos"
```

`say` sends the text to the main bot and shows its reply as it arrives. The
default channel is used unless you pass `-c CANAL`. If the bot is busy, `--modo`
chooses what happens: `cola` (the default, wait for your turn), `dirigir` or
`interrumpir`. Send `para` as the whole message to stop a busy bot. With
`--sin-esperar` (or `--no-wait`), `say` exits as soon as the message is accepted.

To send text that starts with `-`, put it after `--`:

```sh
omabot say -- -texto con guion inicial
```

## List tasks

```sh
omabot tasks --state pr_open
```

Lists tasks in that state. Without `--state`, it lists all tasks. If there are
none, it prints `No hay tareas.` Add `--json` for one JSON object per line.

## List questions and answer

```sh
omabot questions
```

Lists the questions that wait for you. If there are none, it prints
`No hay preguntas pendientes.` Each question shows a short ID. Use that ID to
answer:

```sh
omabot answer 3f2a1b "Sí, adelante"
```

The ID above is only an example; copy the short ID from `omabot questions`.
The answer is sent as the text you type. For a question with a form, use
`campo=valor` pairs or `--por-defecto` instead (see `omabot answer --help`).

## Open the inbox

```sh
omabot bandeja
```

`bandeja` lists what needs you across all bots and channels: questions,
approvals and unread channels. Its subcommands (`posponer`, `archivar`,
`despertar`, `leido`) are described in `omabot bandeja --help`.

## Open the quick chat

```sh
omabot rapido --bot BOT "Revisa este texto antes de enviarlo"
```

`rapido` opens the quick chat window. With text, it opens the window with the
text already written, but it does not send it. Without text, it opens or closes
the window. `--bot BOT` picks the bot; replace `BOT` with the name of a bot on
your team. Binding a key to this command is up to you; omaBOT does not change
your window manager settings.

## Review a contact list from a CSV

```sh
omabot revisar-contactos contactos.csv
```

Reads a local CSV and prints a Markdown review in Spanish: rows, unique contacts,
exact duplicates, uncertain matches, eligible contacts and excluded rows by cause.
A table then gives the class, eligibility and reason for each row. It only reads
the file: it does not use the network or need the daemon.

The output never includes emails, names or companies, only row numbers (the header
is row 1). Neither the output nor the error messages quote the contents of the
file or show its name or path.

`Apto` (eligible) means that the file states permission and records no
unsubscribe. It is not legal authorization to contact anyone.

Headers can be in Spanish or English. Case and accents do not matter, and the
separator can be `,` or `;`:

| Data | Accepted headers | If the column is missing |
| --- | --- | --- |
| Email | `correo`, `email`, `e-mail` | Error |
| Unsubscribed | `baja`, `unsubscribe`, `unsubscribed` | No row is eligible |
| Permission | `permiso`, `permission`, `consent` | No row is eligible |
| Name | `nombre`, `name` | Not compared |
| Company | `empresa`, `company` | Not compared |
| Interest | `interes`, `interest` | Not used to rank |
| Date | `fecha`, `date` | Not used to rank |

- Eligible contacts are ranked in an `Orden de los aptos` section, which states
  the rule in one line: interest first (`alto`, `medio`, `bajo`; also `alta`,
  `media`, `baja` and `high`, `medium`, `low`), then the most recent `AAAA-MM-DD`
  date, then row order. Missing or unrecognized values go last. A contact with
  several rows takes its highest interest and latest date and holds one place.
  Without either column, eligible contacts keep row order. Other columns, such as
  `estado`, are not used. With `--json`, each row has a `position` (`null` if not
  eligible) and the object has a `ranking_note`.
- Rows are compared only when they have the same email. If all their data matches,
  the later ones are exact duplicates. If anything differs, all of them are
  uncertain matches for you to check.
- An unsubscribe, a denied permission or an unknown value in one row excludes
  every row with the same email.
- Rows with different valid emails, the same name (ignoring case, accents and
  extra spaces) and the same company, or no company in one of them, are listed
  apart under `Posible misma persona` as «posible misma persona: lista N fila M y
  lista N fila M», also across lists and in `--json` (`possible_same_person`).
  It is only a warning: rows are never merged and no count changes. Up to 1000
  pairs are kept; `possible_same_person_truncated` says if some were left out.
- With more than 200 rows, the table shows only excluded and uncertain rows and
  says how many are omitted.
- `--json` prints a single JSON object on one line, always with every row.
- The file must be a regular UTF-8 file of up to 5 MiB. On any error, nothing is
  printed to standard output and the exit code is 1.

### Export eligible contacts

```sh
omabot revisar-contactos --exportar-aptos aptos.csv contactos.csv
```

Writes the eligible contacts of one file to a new CSV:

- One row per contact (its first row in the file), in the `Orden de los aptos`
  order, with the original header and columns. The separator and a UTF-8 BOM, if
  any, are kept; lines end in CRLF. The same input always gives the same bytes.
- Any cell (header included) that starts with `=`, `+`, `-`, `@`, a tab, a
  carriage return, a line feed or the full-width `＝`, `＋`, `－`, `＠` gets a
  leading apostrophe, so spreadsheets do not run it as a formula.
- It never overwrites: if the output file exists, it fails with an error and
  writes nothing. You choose where the file goes; nothing is written next to the
  original unless you say so. On Unix the file is readable only by you.
- The screen only shows how many contacts were exported, never their data.
- It takes a single input file and cannot be combined with `--json`.

### Export the review rows

```sh
omabot revisar-contactos --exportar-revision revision.csv evento.csv boletin.csv
```

Writes the review of one to five files to a new CSV, with one row per data row
of the input and no personal data:

- Columns: `lista`, `fila`, `id_contacto`, `clase`, `apto` (`sí`/`no`) and
  `causa_exclusion` (empty if eligible). Lists and rows are numbered as in the
  review; classes and causes use the same Spanish labels.
- `id_contacto` is the first 16 hex characters of the HMAC-SHA256 of the email,
  trimmed and in lowercase, with a key of this installation; it is empty if the
  email is not valid. The same email gets the same id in every list and every run
  on this machine, so you can group rows without seeing the email. Without the key
  the id cannot be computed from an email.
- The key is `contactos-id.key` in the omaBOT data folder (`OMABOT_DATA_DIR`, or
  `omabot` under `XDG_DATA_HOME` or `~/.local/share`). It is created once, with
  32 random bytes and readable only by you, and then only read. Do not share it.
  If it is damaged the export stops with an error; deleting it creates a new key,
  but ids from earlier exports will no longer match.
- Emails, names, companies and any other cell never appear. The same files, in the
  same order, with the same key, always give the same bytes: UTF-8 with BOM, lines
  in CRLF.
- Same safeguards as `--exportar-aptos`: it never overwrites, the file is readable
  only by you on Unix, cells go through the same formula neutralization, and errors
  never name the files (with several lists they say `lista N: …`).
- It cannot be combined with `--json` or `--exportar-aptos`.

### Several lists at once

```sh
omabot revisar-contactos evento.csv boletin.csv bajas.csv
```

With two to five files, the review crosses the lists by email (case-insensitive)
and counts each contact once:

- Rows are identified as `lista N, fila M`, with lists numbered in the order you
  give them. File names never appear, not even in errors (`lista 2: …`).
- If any list records an unsubscribe, or a denied or unknown permission, the
  contact is excluded even if another list grants permission. The reason says
  which list and row state it, for example `Otra lista indica baja (lista 2, fila 7).`
- A list without the `baja` or `permiso` column excludes every contact it contains.
- Giving the same file twice adds no contacts: its rows count as exact duplicates.
- Each contact gets a number, shared by all its rows across lists, so you can group
  them without seeing the email.
- `--json` adds `lists` (rows and missing columns per list) and, per row, `list`,
  `contact`, `cause_origin` (`this_row`, `same_list` or `other_list`), `cause_rows`
  and `reason`.

## Report campaign metrics from a CSV

```sh
omabot informe-campana ventas.csv
```

Reads a local CSV and prints a Markdown report in Spanish, with one row per
campaign and currency: CTR, conversion per click, CPA, ROAS, the dates covered,
and the source file name and rows (the header is row 1). The formulas are at the
end. It only reads the file: it does not use the network or need the daemon. To
keep the report, redirect it: `omabot informe-campana ventas.csv > informe.md`.

```csv
date,campaign,impressions,clicks,conversions,spend,revenue,currency
2026-01-01,Invierno,1000,40,4,80,240,EUR
```

This example gives a CTR of 4 %, a conversion per click of 10 %, a CPA of 20 EUR
and a ROAS of 3.

Headers can be in Spanish or English. Case and accents do not matter:

| Data | Accepted headers | Required |
| --- | --- | --- |
| Date | `fecha`, `date` | Yes |
| Currency | `moneda`, `currency` | Yes |
| Campaign | `campaña`, `campana`, `campaign` | No |
| Impressions | `impresiones`, `impressions` | No |
| Clicks | `clics`, `clicks` | No |
| Conversions | `conversiones`, `conversions` | No |
| Spend | `gasto`, `coste`, `spend` | No |
| Revenue | `ingresos`, `revenue` | No |
| Period | `periodo`, `period` | No |

This is a file as Excel saves it in Spanish, with `;` and decimal commas:

```csv
Fecha;Campaña;Impresiones;Clics;Conversiones;Gasto;Ingresos;Moneda
2026-01-01;Invierno;1000;40;4;80,00;240,00;EUR
```

- Two columns for the same data, such as `gasto` and `coste`, are an error that
  names both. Other columns are ignored.
- Dates must be `YYYY-MM-DD`, such as `2026-01-31`. Formats like `31/01/2026` are
  rejected, because the day and the month can be confused. If Excel changes your
  dates, set that format on the column before saving.
- If a metric column or value is missing, the affected figures show `Sin dato` (no
  data) and the report lists the days; missing data is never counted as zero.
- `Sin base` (no base) means the denominator is zero.
- With `,` as the separator, decimals use a point. With `;`, they use a comma.
- Totals are added up before dividing. Currencies are never converted or mixed,
  and exact duplicate rows are counted once and listed.
- A row with the same date, campaign, currency, period and metrics as an earlier
  one, but written differently (metrics are compared as numbers, so `80,0` equals
  `80`), is added up and gets a `posible duplicado` (possible duplicate) notice
  naming both rows. If the row is a mistake, remove it from the file. With
  `--comparar`, it says whether the row is in the previous (`anterior`) or the
  current (`actual`) file, without its path.
- The file must be a regular UTF-8 file of up to 5 MiB, with at most one value in
  the optional period column.
- `--json` prints one JSON object per line instead, with the totals and the
  unrounded values.
- A campaign with fewer than 1000 impressions or 10 conversions, or with those
  counts missing, gets a `muestra insuficiente` (insufficient sample) notice: its
  figures are not enough to pick a winner. In `--json`, the same text is in
  `sample_warning`, which is absent when the sample is large enough.
- The `Origen y reglas` (origin and rules) section lists the source rows, the
  period, the filters (none: every data row is used, grouped by campaign and
  currency) and the rules version. The same file with the same version always
  gives the same figures.

The report does not pick a winning campaign or explain causes: a difference
between campaigns or periods is a correlation, not proof of a cause.

#### Try it

```sh
printf 'date,campaign,impressions,clicks,conversions,spend,revenue,currency\n2026-01-01,A,200,20,2,40,120,EUR\n2026-01-02,A,800,30,2,40,120,EUR\n2026-01-01,B,0,0,0,0,0,EUR\n' > prueba.csv
omabot informe-campana prueba.csv > informe.md
```

`informe.md` shows campaign A with a CTR of 5,00 % (50 clicks out of 1000
impressions, not the average of the daily rates), campaign B with `Sin base`,
an insufficient-sample notice for both, and `prueba.csv, filas 2-4` as the
source. Running it again gives an identical file; open it with any Markdown
viewer or share it as is.

### Compare two periods

```sh
omabot informe-campana --comparar enero.csv febrero.csv
```

Put the earlier file first. For each campaign and currency, the report shows the
previous value, the current value, the difference and the percentage change of
the totals and rates, with the source file and rows of each period.

- Campaigns are matched only when the name and the currency are exactly the same.
  One that is in a single period is shown with `No aparece` (not present) on the
  other side, and no difference is calculated.
- CTR and conversion per click differences are in percentage points (`p. p.`);
  CPA differences are in the campaign currency. Rates are never added up.
- The percentage change is `Sin base` when the previous value is missing or zero.
  Missing data is never counted as zero.
- The report warns when the periods overlap, have different lengths or include
  incomplete days. A period runs from the first to the last date with rows, so a
  day in between with no rows at all is not detected.
- `--json` prints a single JSON object on one line. Rates and `relative_change`
  are fractions: `0.01` is 1 %, or one percentage point in a rate difference.
- If either file is missing or not valid, nothing is printed to standard output
  and the exit code is 1.
- Insufficient-sample notices and the `Origen y reglas` section appear for each
  file.

### Net sales and ad spend

```sh
omabot informe-ventas-netas ventas.csv gasto.csv
```

The sales file has `fecha`, `campaña`, `ingresos` (gross orders), `devoluciones`
(returns) and `moneda`; the spend file has `fecha`, `campaña`, `gasto` and
`moneda`. With 100 EUR of orders, 15 EUR returned and 25 EUR of spend for the
same campaign and dates, the report shows 85 EUR of net sales and a net ROAS of
3,40.

- Net sales are not the settled balance: they do not subtract fees, holds or
  payout delays.
- The net ROAS is only calculated when campaign, currency and dates match in
  both files. Otherwise the `Motivo` (reason) column says why: no link to the
  spend, zero spend, a different currency or different dates.
- Each figure lists its source file and rows. To recalculate with another spend,
  edit the spend file and run the command again.
- `--json` prints a single JSON array on one line.

## Compare Search Console exports

```sh
omabot informe-busquedas antes.csv ahora.csv [--umbral 100] [--json]
```

This local comparison shows clicks, impressions, CTR, the CTR change in
percentage points, and relative click change for each query and page. Device and
country are included when present in both files. Missing values show as `sin
datos`; a zero baseline shows as `sin base`. `--umbral N` marks comparisons with
fewer impressions than N (100 by default); `--umbral 0` disables the warning.
The report displays `Muestra pequeña: menos de N impresiones` when the threshold
is enabled. Possible internal competition is listed separately.
Markdown output is limited to the 200 rows with the largest absolute click
change; `--json` returns every comparison. The report does not explain causes or
make recommendations. Invalid or unreadable files produce no standard output
and exit with code 1.

## Limits of this reference

- Only the commands listed here were checked against the source. Other commands
  are in `omabot help`.
- Output depends on your data. The lines above show the shape of the output,
  not real values.
- Except for `revisar-contactos`, `informe-campana` and `informe-busquedas`, these commands need
  the daemon running. For diagnostics, use `omabot doctor`.
