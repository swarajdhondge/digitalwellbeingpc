// The dates of the Things pack (design: dates.md). A chosen time is two numbers: `a` is the oldest day and `b` the newest, each as
// "days before today" (0 is today). So one day is a === b. The day that is today comes from the door (usage.today `day`), never
// from the clock of the page. The choice stays while the person moves between pages and starts at today when Pulse opens.
(function (g) {
  'use strict';
  const W = g.ThingsWords.t;
  const MAX_RANGE_DAYS = 366;
  const DAY = 864e5;
  const pad = (n) => String(n).padStart(2, '0');
  const num = (text) => { const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(text || ''); return m ? Date.UTC(+m[1], +m[2] - 1, +m[3]) / DAY : null; };
  const str = (n) => { const d = new Date(n * DAY); return d.getUTCFullYear() + '-' + pad(d.getUTCMonth() + 1) + '-' + pad(d.getUTCDate()); };
  let D;
  const fmtIn = (n, opts) => new Date(n * DAY).toLocaleDateString(D.locale, Object.assign({ timeZone: 'UTC' }, opts));

  D = {
    locale: 'en-GB', today: null, todayN: null, earliestN: null, a: 0, b: 0, listeners: [],
    MAX_RANGE_DAYS,
    str, num,
    // The door says which day is today. The first answer sets it.
    setToday(text) { const n = num(text); if (n !== null) { D.today = text; D.todayN = n; } },
    setEarliest(text) { D.earliestN = text ? num(text) : null; },
    // The oldest day that holds data, as "days before today". Nothing before today is known until the door told the first day.
    maxBack() { return D.todayN === null || D.earliestN === null ? 0 : Math.min(MAX_RANGE_DAYS - 1, Math.max(0, D.todayN - D.earliestN)); },
    nOf(offset) { return D.todayN - offset; },
    dayText(offset) { return str(D.todayN - offset); },
    // Monday is 0.
    weekday(offset) { return ((((D.todayN - offset + 4) % 7) + 7) % 7 + 6) % 7; },
    name(offset, long) { return long ? fmtIn(D.nOf(offset), { weekday: 'long', day: 'numeric', month: 'long' }).replace(/^(\w+) /, D.locale.indexOf('en') === 0 ? '$1, ' : '$1 ') : fmtIn(D.nOf(offset), { weekday: 'short', day: 'numeric', month: 'short' }).replace(',', ''); },
    weekdayName(offset) { return fmtIn(D.nOf(offset), { weekday: 'long' }); },
    dayOfMonth(offset) { return new Date(D.nOf(offset) * DAY).getUTCDate(); },
    // Day and month in the order and with the marks of the language (Intl): 26 Dec, 26. Dez., 12月26日.
    dayMonth(offset, long) { return fmtIn(D.nOf(offset), { day: 'numeric', month: long ? 'long' : 'short' }); },
    // Two days as a range. English keeps the words of the design ("19 to 23 Dec", the day alone when the month is the same); the other languages use
    // the range of Intl, which knows their order and marks (19.\u201323. Dez., 12月19日\uff5e23日).
    rangeText(a, b, long) {
      if (D.locale.indexOf('en') === 0) { const same = fmtIn(D.nOf(a), { month: 'long' }) === fmtIn(D.nOf(b), { month: 'long' }); return W('Things_To', [same ? D.dayOfMonth(a) : D.dayMonth(a, long), D.dayMonth(b, long)]); }
      return new Intl.DateTimeFormat(D.locale, { day: 'numeric', month: long ? 'long' : 'short', timeZone: 'UTC' }).formatRange(new Date(D.nOf(a) * DAY), new Date(D.nOf(b) * DAY));
    },
    // The week (Monday to Sunday) that holds a day: k counts the weeks back from this one; the newest day of this week is today.
    week(offset) { const wd = D.weekday(0), k = Math.floor((offset + 6 - wd) / 7); return { k, a: wd + 7 * k, b: Math.max(0, wd + 7 * k - 6) }; },
    // The month m months back (0 is this month): the first day, and the last day or today.
    month(m) {
      const t = new Date(D.todayN * DAY), first = Date.UTC(t.getUTCFullYear(), t.getUTCMonth() - m, 1) / DAY, last = Date.UTC(t.getUTCFullYear(), t.getUTCMonth() - m + 1, 0) / DAY;
      return { a: D.todayN - first, b: Math.max(0, D.todayN - last), first, last };
    },
    kind(a, b) {
      if (a === b) return 'day';
      const w = D.week(b); if (w.a === a && w.b === b) return 'week';
      for (let m = 0; m < 24; m++) { const x = D.month(m); if (x.a === a && x.b === b) return 'month' + m; }
      return 'days';
    },
    // The words on the button.
    label(a, b) {
      const k = D.kind(a, b);
      if (k === 'day') return a === 0 ? W('Things_Today') : a === 1 ? W('Things_Yesterday') : D.name(a);
      if (k === 'week' && b < 12) return b === 0 ? W('Things_ThisWeek') : W('Things_LastWeek');
      if (k.indexOf('month') === 0) return k === 'month0' ? W('Things_ThisMonth') : fmtIn(D.nOf(b), { month: 'long' });
      return D.rangeText(a, b, false);
    },
    span(a, b) { return a === b ? D.name(a, true) : D.rangeText(a, b, true); },
    // The days to compare with: the day before; the same days of the week before; or the same number of days before.
    prev(a, b) { const len = a - b + 1; return D.kind(a, b) === 'week' ? [a + 7, b + 7] : [a + len, b + len]; },
    set(a, b) { D.a = Math.min(Math.max(a, b, 0), MAX_RANGE_DAYS - 1); D.b = Math.max(0, Math.min(b, D.a)); D.listeners.forEach((f) => f()); },
    // The next time frame one step back (dir 1) or forward (dir -1): a day, a week, a month, or the same number of days. null at an end.
    step(dir, weekly) {
      const a = D.a, b = D.b, k = weekly ? 'week' : D.kind(a, b);
      let x = null;
      if (k === 'week') { const w = D.week(b).k + dir; if (w >= 0) x = D.week(D.week(0).a + 7 * w); }
      else if (k.indexOf('month') === 0) { const m = +k.slice(5) + dir; if (m >= 0) x = D.month(m); }
      else { const len = a - b + 1, nb = b + dir * len; if (nb >= 0) x = { a: nb + len - 1, b: nb }; }
      return x && x.b <= D.maxBack() && x.a < MAX_RANGE_DAYS ? x : null;
    },
    move(dir, weekly) { const x = D.step(dir, weekly); if (x) D.set(x.a, x.b); },
    canBack(weekly) { return D.step(1, weekly) !== null; },
    canForward(weekly) { return D.step(-1, weekly) !== null; },
    isToday() { return D.a === 0 && D.b === 0; },
    on(f) { D.listeners.push(f); }
  };
  g.ThingsDates = D;
})(window);
