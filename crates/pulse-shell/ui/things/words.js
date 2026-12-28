// The words of the Things pack. Every text a person reads is a key `Things_...` of texts/<tag>.json: the shell gives the page the texts of the
// language of the setting (English for a key that the language lacks), through PulseBridge.texts. A key that is not there shows as the key itself
// (and one line in the log), so a missing text is seen at once and never empty.
(function (g) {
  'use strict';
  let map = {};
  const reported = {};
  const has = (key) => Object.prototype.hasOwnProperty.call(map, key);
  const t = (key, args) => {
    let s = has(key) ? map[key] : key;
    if (!has(key) && !reported[key]) { reported[key] = 1; console.error('text missing: ' + key); }
    (args || []).forEach((a, i) => { s = s.split('{' + i + '}').join(String(a)); });
    return s;
  };
  g.ThingsWords = { t, init: (texts) => { map = texts || {}; }, has };
})(window);
