// SVG из tools/icons/svg -> PNG 128x128 с прозрачным фоном в assets/icons.
const { chromium } = require('playwright');
const fs = require('fs');
const path = require('path');
const src = path.join(__dirname, 'svg');
const out = path.join(__dirname, '..', '..', 'assets', 'icons');
(async () => {
  fs.mkdirSync(out, { recursive: true });
  const browser = await chromium.launch();
  const page = await browser.newPage({ viewport: { width: 128, height: 128 } });
  for (const f of fs.readdirSync(src).filter((f) => f.endsWith('.svg'))) {
    await page.goto('file://' + path.join(src, f));
    await page.screenshot({ path: path.join(out, f.replace('.svg', '.png')), omitBackground: true });
  }
  await browser.close();
})();
