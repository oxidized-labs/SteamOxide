# Changelog

## [0.3.0](https://github.com/oxidized-labs/SteamOxide/compare/v0.2.0...v0.3.0) (2026-12-31)


### New

* **bigpicture,overlay:** port screensaver, overlay controls, tray recents, and dynamic collections ([#33](https://github.com/oxidized-labs/SteamOxide/issues/33)) ([0adb51b](https://github.com/oxidized-labs/SteamOxide/commit/0adb51b12a842be9bf76d528afe27818452c7439))
* **economy:** port Market actions, gems, gifts, and Points Shop redemption ([caa1be0](https://github.com/oxidized-labs/SteamOxide/commit/caa1be07eb43678deecbf8be1d87ef7504cee953))
* **economy:** port Market actions, gems, gifts, and Points Shop redemption ([65ffcf6](https://github.com/oxidized-labs/SteamOxide/commit/65ffcf6d5a60a0ff299e7649daa70da9ac12c498))
* **store,community:** port upstream community actions, curators, offers, search, and workshop QOL ([c5dab2f](https://github.com/oxidized-labs/SteamOxide/commit/c5dab2fb8ce4da4384a1fff07999b0ad47300ae0))
* **store,community:** port upstream community actions, curators, offers, search, and workshop QOL ([a61bf17](https://github.com/oxidized-labs/SteamOxide/commit/a61bf1726f07c234ba02899450e700de72dee5f7))
* **ui:** replace app icon with flat oxidized SteamOxide mark ([ff75c78](https://github.com/oxidized-labs/SteamOxide/commit/ff75c7881dee4fd329acef79a2ba54348f0ce919))
* **ui:** replace app icon with flat oxidized SteamOxide mark ([457da9a](https://github.com/oxidized-labs/SteamOxide/commit/457da9aa52eca0b119bcddd9e9eb774bc9d77634))
* **voice:** port Steam voice chat with Linux audio and push-to-talk ([#36](https://github.com/oxidized-labs/SteamOxide/issues/36)) ([5d6142c](https://github.com/oxidized-labs/SteamOxide/commit/5d6142c97a8cf94391ba578b6d2ebef2b7b14c5e))


### Fixes

* **economy:** address review findings for timeout, overflow, demo order, and cache refresh ([3ffe5bd](https://github.com/oxidized-labs/SteamOxide/commit/3ffe5bde63a9fc4c5dc67fb3aceb29ef575605e4))
* revoke tokens on account removal, stabilize voice chat, and harden launch and UI ([#37](https://github.com/oxidized-labs/SteamOxide/issues/37)) ([0bae5b2](https://github.com/oxidized-labs/SteamOxide/commit/0bae5b2ede3d3bb9b51917cf2ec6e6fe882c1247))
* **store,community:** address CodeRabbit review findings ([f636b38](https://github.com/oxidized-labs/SteamOxide/commit/f636b38887447164f13511f4f570b002b2479a3c))

## [0.2.0](https://github.com/oxidized-labs/SteamOxide/compare/v0.1.0...v0.2.0) (2026-12-30)


### New

* **launch:** port upstream Steam Input opt-in, launch option picker, and official Steam auto-close ([866ef40](https://github.com/oxidized-labs/SteamOxide/commit/866ef407ecf6e79b6e41f611b251dc0a346ca652))
* **plugins:** port upstream Plugin API v2 and Big Picture plugin pages ([b2cf299](https://github.com/oxidized-labs/SteamOxide/commit/b2cf299e05bd2b7be22c47a1c6782eee52a73b9e))
* **social:** port upstream friends gameplay info, group chat admin, emoticons, quotes, and wishlist profiles ([03f4b12](https://github.com/oxidized-labs/SteamOxide/commit/03f4b12fa25f8e7689ab4ec91a094616aec5fcc7))


### Fixes

* **launch:** address CodeRabbit review findings on PICS, Steam Input, and tests ([168127a](https://github.com/oxidized-labs/SteamOxide/commit/168127ac02e673852ec5b2f567edc814d8cebe34))
* **library:** address CodeRabbit review findings on texture cache, scroll speed, and CM retries ([56e6104](https://github.com/oxidized-labs/SteamOxide/commit/56e610416975f64ceaeba60f740105a05964698e))
* **plugins:** address CodeRabbit review findings on security, idle, and UI ([62ea297](https://github.com/oxidized-labs/SteamOxide/commit/62ea2972c468c3ec057522ee93f0e359e3612046))
* **plugins:** enforce network consent for image hosts and fix minor review items ([09fb628](https://github.com/oxidized-labs/SteamOxide/commit/09fb628c883f5c6a86ef6b668496bf721862520a))
* **social:** address CodeRabbit review findings ([26bd05f](https://github.com/oxidized-labs/SteamOxide/commit/26bd05f4b1394bbf44cb24516f63e685d5bf093d))


### Faster

* **library:** port upstream library indexing, texture eviction, :443 CM preference, and UX fixes ([b904554](https://github.com/oxidized-labs/SteamOxide/commit/b9045543f12bdbc0801dbeedca7505371b9eaf42))

## 0.1.0 (2026-12-29)


### New

* add in-app diagnostics and GitHub bug reporting ([53475ea](https://github.com/oxidized-labs/SteamOxide/commit/53475ea57c8984a763076eddd1f44d66e966935c))
* **depot:** add crash-safe resume, in-place delta patching, and download scheduling ([#13](https://github.com/oxidized-labs/SteamOxide/issues/13)) ([4a2421d](https://github.com/oxidized-labs/SteamOxide/commit/4a2421d44b94d4eeb0aa6c4302719cdb8fc540cf))
* support Linux in-app updates via package managers and AppImage ([#10](https://github.com/oxidized-labs/SteamOxide/issues/10)) ([d407235](https://github.com/oxidized-labs/SteamOxide/commit/d4072359070f8f05a3685e2365ae9a020b131bfa))


### Fixes

* address diagnostics review findings ([fe64947](https://github.com/oxidized-labs/SteamOxide/commit/fe64947a4e206f9bad718189bb2c29ea3dcf6d54))
* **steamclient:** port upstream Proton/Windows compatibility fixes ([#12](https://github.com/oxidized-labs/SteamOxide/issues/12)) ([a9186d3](https://github.com/oxidized-labs/SteamOxide/commit/a9186d3f3e59fe19d69deecb32c45f7c66aaa090))

## Changelog

SteamOxide starts at 0.1.0.

[Earlier Aurora and SteamInRust releases](docs/CHANGELOG-before-SteamOxide.md)
