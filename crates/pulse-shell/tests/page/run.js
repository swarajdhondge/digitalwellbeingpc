// The page tests of the main screen (the Things pack, ui/things), run by JavaScriptCore: `jsc run.js -- <crate folder>` (the engine of the
// web views of macOS and Linux; a Windows test machine gives the same four things to Microsoft Edge, the project notes).
// The parts that need no DOM are tested here: the dates of the date button (dates.js), the words (words.js) and the keys that the pages ask for.
// The look of the pages is checked in the preview page (ui/things/preview.html) with pictures.
const crate = arguments[0];
var window = this;
var console = { error: function () {} };
const ui = crate + '/ui/things/';
load(ui + 'words.js');
load(ui + 'dates.js');
const T = window.ThingsWords, D = window.ThingsDates;
const en = JSON.parse(read(crate + '/../../texts/en.json'));
T.init(en);

let failed = 0, passed = 0;
function check(name, cond, detail) {
  if (cond) { passed++; return; }
  failed++;
  print('FAIL ' + name + (detail ? ': ' + detail : ''));
}
function eq(name, got, want) { check(name, JSON.stringify(got) === JSON.stringify(want), 'got ' + JSON.stringify(got) + ', want ' + JSON.stringify(want)); }

// ---- the words ----
eq('a key gives its English text', T.t('Things_Today'), 'Today');
eq('slots are filled', T.t('Things_UnderOf', [3, 4]), '3 of 4');
eq('a missing key shows as itself, never empty', T.t('Things_NoSuchKey'), 'Things_NoSuchKey');
check('has() tells a key from a missing one', T.has('Things_Today') && !T.has('Things_NoSuchKey'));

// Every key that a page asks for is in texts/en.json.
const files = ['home', 'controls', 'health', 'insights', 'app', 'allapps', 'settings', 'help', 'firststart', 'frame', 'core', 'dates'];
let asked = 0;
files.forEach((f) => {
  const text = read(ui + f + '.js');
  const re = /'(Things_[A-Za-z0-9]+)'/g;
  let m;
  while ((m = re.exec(text))) { asked++; check('key ' + m[1] + ' of ' + f + '.js is in texts/en.json', Object.prototype.hasOwnProperty.call(en, m[1])); }
});
check('the pages ask for words', asked > 400, String(asked));

// ---- the dates: today is Friday 25 December 2026, the first day with data is 5 October 2026 ----
D.setToday('2026-12-25');
D.setEarliest('2026-10-05');
eq('the first day is 81 days back', D.maxBack(), 81);
eq('Friday is weekday 4 (Monday is 0)', D.weekday(0), 4);
eq('this week runs from Monday to today', D.week(0), { k: 0, a: 4, b: 0 });
eq('last week is Monday to Sunday', D.week(5), { k: 1, a: 11, b: 5 });
eq('a Sunday belongs to the week before', D.week(5).k, D.week(11).k);
eq('this month starts 24 days back', D.month(0).a, 24);
eq('last month ends the day before this month starts', D.month(1).b, 25);
eq('day text counts from the day of the door', D.dayText(0) + ' ' + D.dayText(1) + ' ' + D.dayText(24), '2026-12-25 2026-12-24 2026-12-01');
eq('kind: one day', D.kind(0, 0), 'day');
eq('kind: a week', D.kind(4, 0), 'week');
eq('kind: this month', D.kind(24, 0), 'month0');
eq('kind: some days', D.kind(6, 2), 'days');
eq('label: today', D.label(0, 0), 'Today');
eq('label: yesterday', D.label(1, 1), 'Yesterday');
eq('label: this week', D.label(4, 0), 'This week');
eq('label: last week', D.label(11, 5), 'Last week');
eq('label: this month', D.label(24, 0), 'This month');
eq('label: some days in one month', D.label(6, 2), '19 to 23 Dec');
eq('compare: a day with the day before', D.prev(0, 0), [1, 1]);
eq('compare: a week with the same days of the week before', D.prev(4, 0), [11, 7]);
eq('compare: other days with the same number of days before', D.prev(2, 1), [4, 3]);
D.set(4, 0);
eq('the arrow back moves a week', D.step(1, true), { k: 1, a: 11, b: 5 });
check('this week has no later week', D.step(-1, true) === null && !D.canForward(true));
D.set(0, 0);
eq('one day back is yesterday', D.step(1), { a: 1, b: 1 });
check('today has no later day', !D.canForward());
D.set(81, 81);
check('the first day has no earlier day', !D.canBack());
D.set(7, 3);
eq('a range is kept as the oldest and the newest day', [D.a, D.b], [7, 3]);
D.set(0, 0);

print('things page tests: ' + passed + ' passed, ' + failed + ' failed');
if (failed) throw new Error(failed + ' checks failed');
