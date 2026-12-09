# IRBR

Tauri + Vue alapú igazságügyi szakértői kereséstámogató alkalmazás.

## Termékcél

Az IRBR egy ügyalapú, igazságügyi szakértőt támogató asztali alkalmazás. A célja a kutatási és bizonyítási workflow rendezése, a források értékelhetőségének javítása és az auditálható következtetésképzés támogatása.

## Fókusz

- ügyalapú kutatási workflow
- keresési futamok összeállítása
- hivatalos, tudományos és piaci források priorizálása
- archivált forráskivonatok hash-elt mentése
- auditnyom és Markdown riport export

## Fejlesztés

```bash
npm install
npm run build
```

Tauri futtatáshoz Windows alatt szükséges a Rust toolchain és az MSVC build tools (`link.exe`).

## Telepítő (felhasználóknak)

A felhasználóknak nem kell PowerShellt használniuk: egy kész `setup.exe`-t kapnak, amely dupla kattintással telepíthető (rendszergazdai jog nélkül, magyar nyelvű telepítővel, Start menü- és asztali parancsikonnal). Az elkészítés (GitHub Actions vagy `Telepito-keszitese.bat`) és a felhasználói útmutató: [TELEPITES.md](TELEPITES.md).

## Portable build

Elokeszitesi ellenorzes:

```bash
npm run portable:check
```

Portable csomag build:

```bash
npm run portable:build
```

Sikeres build utan a csomag ide kerul:

- `release/portable/IRBR-portable`
- `release/portable/IRBR-portable.zip`

A portable csomag automatikusan tartalmazza:

- `IRBR.exe`
- `ELSO-INDITAS.txt`
- `RELEASE-MANIFEST.json`
- `README.md`
- `WORKLOG.md`

## Megjegyzés

A korábbi Python/pywebview előtanulmány kivezetésre került. A támogatott runtime most a `src-tauri` + `src` páros.

## Keresés a böngészőben

A keresés a **Böngésző** fülön történik, úgy, mint egy böngészőben (a Windows alatt beépített WebView2 / Chromium motorral):

- A fül tetején a **Keresés minden platformon** mezőbe írt kifejezés minden bekapcsolt platformhoz külön **böngészőfület** nyit, a platform szintaxisára igazított lekérdezéssel:

| Platform | Lekérdezés |
|---|---|
| Google, Google Hírek, Bing, DuckDuckGo | a saját keresőoldal, a Google az operátorokkal és az évhatárral |
| YouTube, Reddit | operátormentes keresőszöveg a platform saját keresőjében |
| Facebook | domainre szűkített Google-keresés (így bejelentkezés nélkül is látszik) |
| Magyar Közlöny, Nemzeti Jogszabálytár, KSH, Bíróságok, Közbeszerzési Értesítő | domainre szűkített Google-keresés |
| Anonimizált bírósági határozatok (e-akta), Kúria jogegységi határozatok | útvonalra szűkített Google-keresés (`site:domain/útvonal`) + a platform saját keresőoldala |

- A **Tudományos kutatás** fül ugyanígy működik, külön fülsorral és külön keresővel: Google Scholar (évszűrő `as_ylo`/`as_yhi`), PubMed, Europe PMC, Semantic Scholar, BASE, CORE, arXiv (saját keresőoldalak, évszűrővel ahol van), valamint MTMT és REAL-J (domainre szűkített Google-keresés). A két fül találatai nem keverednek, és külön futamként rögzülnek.
- A fülek **lustán töltődnek**: az első azonnal betölt, a többi akkor, amikor rákattintasz. A fül a platform nevét viseli.
- A **Platformok** menüben kapcsolhatók ki a platformok; a választás megmarad.
- Az **Archiválás** gomb az aktív fül *megjelenített* szövegét menti (azt, amit látsz, bejelentkezést kérő oldalon is) a hash-elt archívumba, az oldal által jelzett közzétételi és módosítási idővel. A mentés az aktuális keresési futamhoz kapcsolódik.
- Minden keresés futamként rögzítődik (a megnyitott címekkel), és az audit napló is tartalmazza.
- A Google hozzájárulási oldalát vagy captchát egyszer kell elfogadni/megoldani a böngészőfülön.

A találatok visszajuttatása (archiváláskor) IPC nélkül történik: az oldalba injektált szkript egy megszakított navigációval adja át a szöveget, ezért a betöltött idegen oldal nem fér hozzá az alkalmazás parancsaihoz.

## Egyszerű és Haladó mód

Az **Egyszerű** mód (alapértelmezett) a napi munka fülei: Ügyek, Böngésző, Archivum, Riport. A **Haladó** mód ezen felül a Bemutató, az Előzmények és az Audit fület mutatja.

## Előzmények és export (Haladó mód)

- **Szolgáltatói idő:** az archivált források külön tárolják a közzététel, a módosítás, a megfigyelés (Wayback snapshot) és a begyűjtés idejét. A közzétételi időt az oldal jelzése adja (`<meta>`, `<time>`); ha nincs, üres marad, a begyűjtés ideje nem helyettesíti. A frissesség (friss / elavult / ismeretlen) tier-függő küszöb szerint számolódik.
- **Rekordvizsgáló:** egy forrásra kattintva látszik az eredet, az időpontok, az integritás (az archivált fájl SHA-256 értéke a rögzítettel egyezik-e), a kapcsolódó rekordok (azonos tartalom, történet, domain, futam) és az auditesemények.
- **Előzmények:** szűrés szöveg (ékezet- és kisbetű-független), domain, tier, státusz, döntés, típus és dátum szerint, idővonallal és lapozással.
- **Export:** CSV (képletvédelemmel, Excel-barát), JSON, nyomtatható HTML és STIX 2.1; a szűrők az exportba is bekerülnek. A fájlok az adatmappa `exports/` könyvtárába kerülnek.
- **Futamok összehasonlítása:** minden futam elmenti a megnyitott címeit; az új, a kiesett és a tier-t váltó elemek az Előzmények fülön hasonlíthatók össze.

Az ötletek egy része a Crucix (AGPL-3.0) nyílt forráskódú projektből származik; kód nem került átvételre, a megoldások önállóan, Rustban készültek.

## Ügyhatár, véglegesítés és kiadás

- **Ügyhatár (adatbázis-szinten):** egy forrás csak a saját ügyének keresési futamára hivatkozhat (triggerek), a futam-összehasonlítás és a rekordvizsgálat ügyhöz kötött. A felület a hosszabb műveleteket (keresés, archiválás) az indításkor rögzített ügyhöz köti: ügyváltás után a késői válasz nem ír másik ügy állapotába, és a böngészőfül a saját ügyét és futamát viseli (másik ügy füle nem archiválható). A régi adatbázis ellentmondó rekordjait a migráció nem javítja, hanem az auditnaplóban felsorolja.
- **Archiválás kijelölt szöveggel:** a böngészőpanelben a „Csak a kijelölt szöveg" pipa (alapból bekapcsolva) esetén csak az oldalon kijelölt szöveg kerül az archívumba; a rögzítés módja (kijelölt részlet / teljes oldal) és a 20 000 karakteres csonkolás ténye a rekordban, az exportban és a kiadási záradékban is szerepel. Kijelölés nélkül a program nem ment semmit.
- **Tervezet és végleges kiadás:** a riport-tervezet szabadon exportálható, de a fájl „TERVEZET – nem végleges kiadás" jelölést kap. A **végleges kiadás** csak mentett, „véglegesített" ügyállapotból készülhet, a szakértő saját jóváhagyásával (név). A háttérrendszer érvényesíti a szabályokat: van végleges konklúzió, „igen" véglegesíthetőség, nincs nyitott kérdés, van felhasználhatónak jelölt forrás, a felhasználható forrásokhoz van bizonyítási kivonat, a validált forrásokhoz ellenőrzési metaadat, és az archivált fájlok SHA-256 értéke egyezik a rögzítettel. A kiadott verzió **változtathatatlan** (adatbázis-trigger), ügyállapot-pillanatképet (mellékletek és értékelések pontos változata) és kiadási záradékot (verzió, jóváhagyó, időpont, pillanatkép-hash) tartalmaz.
- **Tesztek:** `cargo test --lib` (47 teszt, köztük két mintaügy végigvitele) és `npm run test:web` (az audit 1. és 2. hibáját bizonyító ügyváltásos és véglegesítési próbák).

## Bizonyíték-napló (aláírt lánc és időbélyeg)

Minden rögzítés (forrás archiválása, keresési futam) egy **hozzáfűzhető naplóbejegyzés** az Archívum fülön látható *Bizonyíték-naplóban*:

- A bejegyzés rögzíti az URL-t, az eredeti címet, a tartalom és az archivált fájl SHA-256 hash-ét, a rögzítés módját (teljes oldal / kijelölés, csonkolás), az oldal közzétételi és módosítási idejét, a keresőszöveget és a platformot, a helyi és UTC időt, az app verzióját és az operációs rendszert.
- Minden bejegyzés tartalmazza az **előző bejegyzés hash-ét** (hash-lánc) és **ed25519 aláírást** kap. A módosítás, törlés vagy átrendezés a **Lánc ellenőrzése** gombbal kiderül (az archivált fájlok hash-ét is újraszámolja). Az adatbázis triggerei is tiltják a módosítást.
- A **TSA-időbélyeg** (RFC 3161) a lánc fejének hash-ére kér független időpontot. Csak `http://` című szolgáltatót fogad el. Az alapértelmezett ingyenes szolgáltató **nem minősített**; minősített (eIDAS) szolgáltató címe is megadható.
- A böngésző eszköztárának **✂ Képkivágás** gombja (Windows) az oldalon húzással kijelölt területet rögzíti: a **teljes látható nézet eredeti képét** és a **kivágást** is elmenti (`*_nezet.png`, `*_kivagas.png` az archívum mappában), mindkettő SHA-256 hash-sel. A kivágás koordinátái (CSS és képpont), a nézet mérete, a pixelsűrűség, a görgetési helyzet, az URL, a cím, a keresőszöveg és a böngésző azonosítója a naplóba kerül; a **Lánc ellenőrzése** a képfájlok hash-ét is újraszámolja. A kivágás forrásként az Archívumban és az exportokban is megjelenik (rögzítés módja: képkivágás).
- A **📄 PDF-mentés** gomb (Windows) az aktuális oldal PDF-jét menti (A4, a látott *képernyő* nézetből, nem a nyomtatási stíluslappal; háttérrel). Minden oldalon fejléc (URL, cím) és lábléc (**egyedi rögzítési token**, UTC idő, oldalszám) kerül rá. A token az ügyből, az időből és egy véletlen részből áll; a PDF SHA-256 hash-éhez a naplóbejegyzés köti (a token a PDF-ben látható, a hash-t nem lehet saját magába írni). A PDF az Archívumban forrásként is megjelenik; a **Lánc ellenőrzése** a PDF hash-ét is újraszámolja. Korlát: a görgetéssel utólag betöltődő (végtelen görgetésű) tartalom csak annyiban kerül a PDF-be, amennyi már betöltődött.
- Az **Aláírás kártyával** (Windows) a napló exportját a szakértő saját tanúsítványával írja alá: a Windows tanúsítványtárából választható (a kártya vagy token illesztőprogramja ide teszi), a PIN-t a Windows kéri be, a privát kulcs nem hagyja el a kártyát. Az eredmény **CMS (PKCS#7) különálló aláírás** (`*.json.p7s`) SHA-256-tal, amit a Windows CryptoAPI készít, és az alkalmazás azonnal ellenőriz. Az aláírás ténye (aláíró, kibocsátó, tanúsítvány-ujjlenyomat, a lánc feje) aláírt naplóbejegyzés; az **Aláírások ellenőrzése** újraellenőrzi őket, a **Lánc ellenőrzése** a két fájl hash-ét is. Külső ellenőrzés: `openssl cms -verify -binary -inform DER -in <fájl>.json.p7s -content <fájl>.json -noverify` (a tanúsítványlánc ellenőrzéséhez `-CAfile`). Az aláírás csak ép láncra készül. Minősített (QES) hatása annyiban van, amennyiben a kiválasztott tanúsítvány minősített; ezt a tanúsítvány kibocsátója határozza meg, az alkalmazás nem vizsgálja.
- Az **Exportálás** JSON-t és `.tsr` fájlokat ír, benne a nyilvános kulccsal és a hash-szabállyal, így a napló az alkalmazás nélkül is ellenőrizhető.

Korlátok: a helyi kulcs (`irbr_signing.key`, az adatbázis mellett) az integritást védi, az aláíró személyét nem igazolja. Az alkalmazás a TSA válaszából a lenyomat- és nonce-egyezést ellenőrzi, a TSA aláírásának tanúsítványláncát nem; ezt az exportált `.tsr` fájlon `openssl ts -verify` végzi. A kártyás (minősített) aláírás külön, későbbi lépés.
