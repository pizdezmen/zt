# Плоские значки вещей без модели (128x128, прозрачный фон).
#
# Как пересобрать: `python3 tools/icons/make_icons.py` пишет SVG в
# tools/icons/svg/, потом `node tools/icons/render.js` (нужен Playwright)
# переводит их в PNG в assets/icons/. PNG встроены в игру при сборке
# (crates/client/src/item_icons.rs, список DRAWN).
S='stroke="#1b1f1c" stroke-width="3" stroke-linejoin="round" stroke-linecap="round"'
def cart(x, y, w, h, tip, body, base='#b08a3a'):
    # патрон стоя: гильза + пуля
    return (f'<rect x="{x}" y="{y+tip}" width="{w}" height="{h-tip}" rx="2" fill="{body}" {S}/>'
            f'<path d="M{x} {y+tip} q0 {-tip} {w/2} {-tip} q{w/2} 0 {w/2} {tip} z" fill="#b87333" {S}/>'
            f'<rect x="{x-1}" y="{y+h-6}" width="{w+2}" height="6" rx="1" fill="{base}" {S}/>')
I = {
'water': f'<rect x="54" y="12" width="20" height="12" rx="2" fill="#2d6fa3" {S}/><path d="M52 24h24v8c10 6 14 12 14 22v52c0 5-4 8-8 8H46c-4 0-8-3-8-8V54c0-10 4-16 14-22z" fill="#8cc4ea" fill-opacity=".9" {S}/><rect x="40" y="62" width="48" height="22" fill="#3d86c2" {S}/><path d="M48 44v56" stroke="#fff" stroke-opacity=".5" stroke-width="5" stroke-linecap="round"/>',
'canned_food': f'<path d="M30 34v62c0 7 15 12 34 12s34-5 34-12V34" fill="#b9bcbf" {S}/><path d="M30 50h68v36H30z" fill="#c8483c"/><path d="M30 50h68M30 86h68" {S}/><ellipse cx="64" cy="34" rx="34" ry="12" fill="#dfe2e4" {S}/><ellipse cx="64" cy="34" rx="24" ry="7" fill="none" stroke="#9a9ea2" stroke-width="2"/><rect x="50" y="60" width="28" height="16" rx="3" fill="#f3e3c3"/>',
'bandage': f'<path d="M72 40h30v58H72z" fill="#efe9dc" {S}/><circle cx="44" cy="69" r="32" fill="#f6f2ea" {S}/><circle cx="44" cy="69" r="12" fill="#d9d1c0" {S}/><path d="M78 52h18M78 64h18M78 76h18M78 88h18" stroke="#cfc6b3" stroke-width="2"/>',
'medkit': f'<path d="M48 30v-8h32v8" fill="none" {S}/><rect x="16" y="30" width="96" height="74" rx="10" fill="#c23b32" {S}/><rect x="56" y="44" width="16" height="46" fill="#fff"/><rect x="41" y="59" width="46" height="16" fill="#fff"/>',
'ammo_9mm': cart(28,40,18,52,14,'#d4a64a')+cart(55,34,18,52,14,'#d4a64a')+cart(82,40,18,52,14,'#d4a64a'),
'ammo_45': cart(24,40,24,52,16,'#c9a24a')+cart(52,34,24,52,16,'#c9a24a')+cart(80,40,24,52,16,'#c9a24a'),
'ammo_556': cart(34,14,14,96,26,'#d9ad4f')+cart(57,10,14,96,26,'#d9ad4f')+cart(80,14,14,96,26,'#d9ad4f'),
'ammo_762': cart(36,8,18,108,30,'#c08e3c')+cart(62,8,18,108,30,'#c08e3c')+'',
'ammo_12g': f'<rect x="26" y="20" width="30" height="80" rx="4" fill="#b83a2e" {S}/><rect x="24" y="86" width="34" height="18" rx="2" fill="#d4a64a" {S}/><rect x="70" y="20" width="30" height="80" rx="4" fill="#b83a2e" {S}/><rect x="68" y="86" width="34" height="18" rx="2" fill="#d4a64a" {S}/>',
'flashlight': f'<rect x="14" y="52" width="62" height="26" rx="5" fill="#3b4252" {S}/><path d="M76 48h12l10-10v54l-10-10H76z" fill="#5a6478" {S}/><ellipse cx="98" cy="65" rx="5" ry="25" fill="#fff4b0" {S}/><path d="M30 58v14M38 58v14M46 58v14" stroke="#5a6478" stroke-width="3"/><path d="M110 46l10-6M112 65h12M110 84l10 6" stroke="#f3d65a" stroke-width="4" stroke-linecap="round"/>',
'matches': f'<rect x="18" y="56" width="92" height="46" rx="4" fill="#d9c08a" {S}/><rect x="18" y="56" width="92" height="12" fill="#6b4a2e" {S}/><path d="M38 52l12-30M58 52l6-32M78 52l-2-30" stroke="#e8d6ad" stroke-width="5" stroke-linecap="round"/><circle cx="50" cy="22" r="5" fill="#c23b32"/><circle cx="64" cy="20" r="5" fill="#c23b32"/><circle cx="76" cy="22" r="5" fill="#c23b32"/><rect x="40" y="76" width="48" height="14" rx="3" fill="#c23b32"/>',
'nails': ''.join(f'<g transform="rotate({a} 64 64) translate({dx} 0)"><rect x="48" y="22" width="32" height="7" rx="2" fill="#9aa1a8" {S}/><path d="M60 29h8v62l-4 12-4-12z" fill="#b8bec4" {S}/></g>' for a,dx in [(-28,-14),(0,0),(26,16)]),
'cloth': f'<path d="M18 46c14-8 30-8 46 0s32 8 46 0v52c-14 8-30 8-46 0s-32-8-46 0z" fill="#8e9a6a" {S}/><path d="M18 62c14-8 30-8 46 0s32 8 46 0M18 80c14-8 30-8 46 0s32 8 46 0" fill="none" stroke="#6f7a50" stroke-width="3"/>',
'cap': f'<path d="M24 74c0-28 18-44 40-44s40 16 40 44z" fill="#3f6b8f" {S}/><path d="M24 74h84c12 0 16 10 4 14H24z" fill="#335a78" {S}/><circle cx="64" cy="30" r="5" fill="#335a78" {S}/><path d="M64 34v40" stroke="#2c4d66" stroke-width="3"/>',
'jacket': f'<path d="M46 18l18 10 18-10 26 14 10 44-16 4-4-22v58H30V54l-4 22-16-4 10-44z" fill="#6b5a3e" {S}/><path d="M64 28v84" stroke="#1b1f1c" stroke-width="3"/><path d="M46 18l18 24 18-24" fill="#5a4b33" {S}/><rect x="38" y="72" width="16" height="10" rx="2" fill="#5a4b33" {S}/><rect x="74" y="72" width="16" height="10" rx="2" fill="#5a4b33" {S}/>',
'gloves': f'<path d="M22 108V64l-8-16c-2-6 6-10 10-4l8 12V30c0-6 9-6 9 0v22V22c0-6 9-6 9 0v30V26c0-6 9-6 9 0v30V36c0-6 8-6 8 0v50c0 10-8 22-18 22z" fill="#a07a4a" {S}/><rect x="22" y="100" width="44" height="14" rx="3" fill="#7d5e38" {S}/><path d="M86 108V64l-8-16c-2-6 6-10 10-4l8 12V30c0-6 9-6 9 0v22V22c0-6 9-6 9 0v30" fill="none" stroke="none"/>',
'boots': f'<path d="M28 18h30v54l34 14c10 4 14 10 14 18v6H24V24z" fill="#5c4632" {S}/><rect x="24" y="104" width="82" height="10" rx="2" fill="#2e2620" {S}/><path d="M28 34h30M28 48h30M58 72l-10 10" stroke="#3d2f22" stroke-width="3"/><path d="M36 26l14 6M36 40l14 6M36 54l14 6" stroke="#d9c08a" stroke-width="3" stroke-linecap="round"/>',
'backpack_hiking': f'<path d="M36 26c0-10 8-16 28-16s28 6 28 16v80c0 6-4 10-10 10H46c-6 0-10-4-10-10z" fill="#4f6b3f" {S}/><path d="M36 26c10 8 46 8 56 0v18c-10 8-46 8-56 0z" fill="#3e5631" {S}/><rect x="44" y="62" width="40" height="34" rx="6" fill="#3e5631" {S}/><path d="M48 70h32" {S}/><path d="M28 50v50M100 50v50" stroke="#2f2a24" stroke-width="6" stroke-linecap="round"/><rect x="30" y="104" width="68" height="10" rx="5" fill="#a5463b" {S}/>',
'backpack_small': f'<path d="M44 46c0-24 40-24 40 0" fill="none" stroke="#1b1f1c" stroke-width="6"/><path d="M44 46c0-24 40-24 40 0" fill="none" stroke="#5a4c68" stroke-width="3"/><rect x="22" y="44" width="84" height="62" rx="12" fill="#6a5a7c" {S}/><path d="M22 62h84" {S}/><rect x="56" y="56" width="16" height="12" rx="2" fill="#c9a54a" {S}/>',
}
import os
out = os.path.join(os.path.dirname(os.path.abspath(__file__)), 'svg')
os.makedirs(out, exist_ok=True)
for k,v in I.items():
    open(os.path.join(out, f'{k}.svg'), 'w').write(f'<svg xmlns="http://www.w3.org/2000/svg" width="128" height="128" viewBox="0 0 128 128">{v}</svg>')
print(len(I))
