# How not to be evil

*Pricing research for the hosted edition, December 2026, and the rules we
take from it.*

The QR code market is crowded and its reputation is poor. Most of what
people hate about it is a pricing or billing choice, not a technical one.
This doc records what competitors do, which of those habits we refuse, and
the lineup that follows.

## What the market charges

| | Typical market | Examples |
|---|---|---|
| Free | Static codes free; free dynamic codes are capped | QR TIGER: 3 dynamic codes, 500 scans each |
| Cheapest paid dynamic | ~$5–9/mo, often annual-only | Scanova, QR TIGER ($7, 12 codes), Uniqode ($9 annual), QRCodeChimp |
| Custom domain | Locked to mid/top tiers | QR TIGER $37/mo, QRplanet $40/mo, Uniqode $49/mo, QRStuff $2,700/yr |
| Analytics | Retention capped on low tiers (90/180 days); city/GPS only on top tiers | Uniqode, Bitly |
| One-time payment | Niche | OwnQR ~$15 per code, Vitalicio $49 for 120 codes |

Figures were collected from vendor and comparison pages checked between July
and October 2026; many are vendor-written. Re-check before quoting them.

## What people hate (the evil list)

1. **Codes held hostage.** The most common complaint by far. A trial lapses
   and the printed code stops working or redirects to the vendor's own page
   until you pay. Bitly's QR-Code-Generator.com does this after a 14-day
   trial (1.5/5 on Trustpilot over 9,200+ reviews); QRFY, QR.io and QR
   TIGER's scan cap behave similarly.
2. **"Monthly" prices that are really annual**, revealed at checkout.
3. **Caps on codes, scans or analytics retention** that turn a working
   campaign into an upsell.
4. **Custom domains priced as an enterprise feature.**

## Our rules

1. **A printed code keeps working.** If a subscription lapses, dynamic codes
   keep redirecting to their last target. What stops is editing, creating
   and new analytics. The resolver never checks billing.
2. **No lock-in.** Codes can be exported, and a customer whose codes use
   their own domain can point that domain at a self-hosted Community Edition
   and keep every printed code working. Open core makes this real.
3. **Prices mean what they say.** A real monthly option next to the annual
   one; the checkout total matches the pricing page.
4. **No scan caps, no code caps, no analytics expiry** on paid plans. Abuse
   is handled by fair use and abuse review, not by metering honest users.
5. **Static codes are actually static.** Free static codes encode the content
   directly and never pass through our servers.

## The lineup

| Plan | Price | Includes |
|---|---|---|
| Free | $0, no account | Static codes |
| Dynamic | ~$2.99/mo or $29/yr | Unlimited dynamic codes, scan tracking, on our shared domain |
| Pro | ~$5.99/mo or $59/yr | Dynamic + custom domains + full analytics |

Teams (multiple users per account) are deferred.

### Why not a $0.99 tier

Card fees are roughly 2.9% + 30¢ per charge in the US, so $0.99/mo loses
about a third to fees; $3.99/mo loses ~10.5%; $36/yr ~3.7%. A $0.99
subscriber also costs the same support and chargeback risk, and cheap
casual subscriptions lapse most, which is exactly where rule 1 costs us.

### Why not a hosted CE plan

It would cost more than Pro and offer less (CE has no custom domains), and
running one instance per customer is the most expensive way to host. CE's
real extra is multiple users; that returns later as Teams.

## Risks we accept knowingly

- **Unlimited redirects attract phishing.** One flagged link can get the
  shared resolver domain blocklisted and break every customer. Payment
  before dynamic codes, URL reputation checks and fast takedown are
  required, not optional.
- **Custom domains carry support cost** (DNS help, certificates) even with
  the domain service doing the heavy lifting.
- **Rule 1 has a cost**: lapsed accounts still consume redirect capacity.
  We accept it; it is the product's reputation.

## Sources

- [Uniqode – best dynamic QR generators 2026](https://www.uniqode.com/blog/dynamic-qr-code/best-free-dynamic-qr-code-generators)
- [QRLynx – what 12 platforms charge](https://qrlynx.com/blog/dynamic-qr-code-pricing)
- [qr-top – dynamic QR real cost, fine print](https://qr-top.com/en/blog/dynamic-qr-code-real-cost)
- [Consumer Rights Wiki – Bitly QRCodeGenerator.com lockout](https://consumerrights.wiki/w/Bitly_QRCodeGenerator.com_QR_code_lockout)
- [QR Nova – QR subscription scam deep dive](https://qrcodenova.com/en/blog/qr-code-subscription-scam)
- [QR TIGER – white-label domains](https://qrcode-tiger.com/how-do-i-set-up-your-own-domain-to-a-dynamic-qr-code-generator-white-label), [Uniqode pricing](https://www.uniqode.com/pricing), [QRplanet pricing](https://qrplanet.com/pricing), [QRStuff pricing](https://qrstuff.com/pricing)
- [OwnQR on Capterra](https://www.capterra.com/p/10047983/OwnQR/), [Vitalicio on AppSumo](https://appsumo.com/products/vitalicio/)
- [Stripe pricing](https://stripe.com/pricing)
