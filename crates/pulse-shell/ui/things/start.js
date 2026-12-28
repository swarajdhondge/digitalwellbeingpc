// Opens the pack. The preview page sets PULSE_NO_AUTOSTART when it wants to prepare the page first.
(function (g) {
  'use strict';
  if (!g.PULSE_NO_AUTOSTART) g.addEventListener('load', () => { g.ThingsFrame.start(); });
})(window);
