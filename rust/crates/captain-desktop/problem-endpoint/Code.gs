// Receives the text of problem reports from the Captain app and writes each as a row of a private
// spreadsheet in the account that deploys it. Runs on Google Apps Script; README.md says how.
//
// Anyone can find this file, so it holds no secret: `setup` makes a token and keeps it in the
// script's own properties. A post without the token writes nothing.

const MAX_CHARS = 400000;
const MAX_REPORTS = 50;
const MAX_ROWS_A_DAY = 500;
const LIMITS = { text: 5000, page: 100, version: 100 };

// Run once from the editor. Running it again shows the same token and spreadsheet.
function setup() {
  const props = PropertiesService.getScriptProperties();
  if (!props.getProperty('sheet')) {
    const book = SpreadsheetApp.create('Captain 问题报告');
    const sheet = book.getSheets()[0];
    // Plain text, so a sentence that starts with "=" is never run as a formula.
    sheet.getRange('A:D').setNumberFormat('@');
    sheet.appendRow(['时间', '哪里不对', '页面', '版本']);
    sheet.setFrozenRows(1);
    props.setProperty('sheet', book.getId());
  }
  if (!props.getProperty('token')) {
    props.setProperty('token', (Utilities.getUuid() + Utilities.getUuid()).replace(/-/g, ''));
  }
  console.log('口令 / token: ' + props.getProperty('token'));
  console.log('表格 / sheet: ' + SpreadsheetApp.openById(props.getProperty('sheet')).getUrl());
}

function doPost(e) {
  const props = PropertiesService.getScriptProperties();
  const body = e && e.postData ? e.postData.contents : '';
  if (!body || body.length > MAX_CHARS) return answer('size');
  let sent;
  try {
    sent = JSON.parse(body);
  } catch (_) {
    return answer('json');
  }
  const token = props.getProperty('token');
  if (!token || !sent || !same(sent.token, token)) return answer('token');
  const rows = rowsOf(sent.reports);
  if (!rows) return answer('reports');

  const lock = LockService.getScriptLock();
  if (!lock.tryLock(10000)) return answer('busy');
  try {
    // A leaked token must not fill the spreadsheet.
    const today = Utilities.formatDate(new Date(), 'UTC', 'yyyy-MM-dd');
    const [day, count] = (props.getProperty('count') || '').split(' ');
    const before = day === today ? Number(count) : 0;
    if (before + rows.length > MAX_ROWS_A_DAY) return answer('limit');
    const sheet = SpreadsheetApp.openById(props.getProperty('sheet')).getSheets()[0];
    const at = new Date().toISOString();
    const range = sheet.getRange(sheet.getLastRow() + 1, 1, rows.length, 4);
    range.setNumberFormat('@').setValues(rows.map((r) => [at].concat(r)));
    SpreadsheetApp.flush();
    props.setProperty('count', today + ' ' + (before + rows.length));
  } finally {
    lock.releaseLock();
  }
  return answer(null, rows.length);
}

// The reports as [text, page, version] rows; null when anything is not as the app sends it.
function rowsOf(reports) {
  if (!Array.isArray(reports) || !reports.length || reports.length > MAX_REPORTS) return null;
  const rows = [];
  for (const r of reports) {
    if (!r || typeof r !== 'object') return null;
    const row = [];
    for (const key of ['text', 'page', 'version']) {
      if (typeof r[key] !== 'string' || r[key].length > LIMITS[key]) return null;
      row.push(r[key]);
    }
    rows.push(row);
  }
  return rows;
}

// Compares in the same time wherever the first difference is.
function same(a, b) {
  if (typeof a !== 'string' || a.length !== b.length) return false;
  let diff = 0;
  for (let i = 0; i < b.length; i++) diff |= a.charCodeAt(i) ^ b.charCodeAt(i);
  return diff === 0;
}

function answer(error, kept) {
  const body = error ? { ok: false, error: error } : { ok: true, kept: kept };
  return ContentService.createTextOutput(JSON.stringify(body)).setMimeType(
    ContentService.MimeType.JSON,
  );
}
