# PhysicalEconomy

[English](README.md)

> **Erken erişim.** Botlarla denendi, henüz gerçek bir sunucuda uzun süre çalışmadı. Bedrock formları
> denenmedi. Kullanmadan önce verilerinizi yedekleyin.

Fiziksel eşyaları para olarak kullanan Pumpkin eklentisi. Hangi eşyanın para olduğunu ve değerini
`config.toml` belirler. Oyuncular `/bank` ile paralarını hesaplarına yatırır ve hesaplarından çeker.

Bakiyeleri **PVault** tutar; bu eklentinin ayrı bir hesap defteri yoktur. PumpkinAH gibi PVault
kullanan eklentiler aynı bakiyeyi görür.

## Kurulum

1. `pvault.wasm` ve `physical_economy.wasm` dosyalarını `plugins/` klasörüne koyun.
2. Sunucuyu başlatın ve istenen izinleri onaylayın: `fs.read.data`, `fs.write.data`.
   Konsol etkileşimli değilse `pumpkin.toml` içine yazın:

   ```toml
   [plugins.overrides.PhysicalEconomy]
   allowed_permissions = ["fs.read.data", "fs.write.data"]
   ```

3. `plugins/data/PhysicalEconomy/config.toml` dosyasını düzenleyip `/bank admin reload` yazın.

| Dosya | İçerik |
|---|---|
| `config.toml` | Ayarlar ve para birimleri |
| `lang/tr.toml`, `lang/en.toml` | Mesajlar. Yeni dil için `lang/<kod>.toml` ekleyin; eksik satırlar varsayılan dilden gelir |
| `journal.jsonl` | İşlem günlüğü. **Silmeyin, elle değiştirmeyin** |

Ayar dosyası hatalıysa hiçbir şey değişmez, eski ayarlar geçerli kalır. Sunucu hatalı dosyayla
açılırsa banka kapalı kalır ve nedeni konsola yazılır.

## Komutlar ve izinler

| Komut | İş | İzin |
|---|---|---|
| `/bank` (`/banka`) | Menüyü açar | `PhysicalEconomy:command.bank` |
| `/bank balance` | Bakiye ve üzerindeki paranın dökümü | `PhysicalEconomy:command.bank` |
| `/bank deposit all` \| `hand` \| `<para>` | Yatırır | `PhysicalEconomy:bank.deposit` |
| `/bank withdraw <tutar>` | Tutarı en az sayıda eşyayla öder | `PhysicalEconomy:bank.withdraw` |
| `/bank withdraw <para> [adet]` | Seçilen paradan çeker | `PhysicalEconomy:bank.withdraw` |
| `/butunle`, `/bütünle`, `/bank compact` | Üzerindeki parayı en az yuva kaplayacak şekilde bozar | `PhysicalEconomy:bank.compact` |
| `/bank pack` | Kaynak paketini yeniden gönderir | `PhysicalEconomy:command.bank` |
| `/bank admin give <oyuncu> <para> [adet]` | Para eşyası verir (kimsenin bakiyesinden düşmez) | `PhysicalEconomy:admin.give` |
| `/bank admin reload` | Ayarları ve dilleri yeniler | `PhysicalEconomy:admin.reload` |
| `/bank admin journal`, `resolve <no>` | Açık işlemleri listeler, incelenmiş olanı siler | `PhysicalEconomy:admin.journal` |

`admin.*` dışındaki izinler herkese açıktır. `admin.*` izinleri operatör seviyesi 3 ister. GourdPerms'te bu düğümleri
gruplara aynen yazarak verebilir veya kaldırabilirsiniz. `/bank` alt komutlarının hepsi
`command.bank` iznini de gerektirir.

## Para birimleri

```toml
[[currency]]
id = "banknot_100"
value = "100"            # PVault'un ondalık basamağından hassas olamaz
[currency.match]         # HEPSİ tutmalı
item = "minecraft:paper"
custom_data = { physicaleconomy = { para = "banknot_100" } }
[currency.give]          # çekimde verilen eşyaya eklenenler (koşullar zaten eklenir)
custom_name = "&a&lBanknot &7(100)"
lore = ["&7Değeri: &f100"]
item_model = "physicaleconomy:banknote_100"
```

| Anahtar | Anlamı |
|---|---|
| `name` | Mesajlarda görünen ad. Yazılmazsa eşyanın adı, o da yoksa `id` |
| `deposit`, `withdraw` | Varsayılan `true`. `withdraw = false`: yalnızca yatırılabilir |
| `allow_customised` | Koşullarda geçmeyen ek özellikleri olan eşya da sayılsın mı? Sade eşyada varsayılan hayır, özel eşyada evet |

`match` ve `give` şunları anlar: `item`, `custom_name`, `lore`, `item_model`, `custom_model_data`,
`custom_data`, `enchantments` ve diğer her bileşen için `components`. `glint` yalnızca `give` içindir.

```toml
components = { "minecraft:rarity" = "epic" }
```

- `custom_data` için yazdıklarınızın eşyada **bulunması** yeter, fazlası sorun olmaz.
- Birden çok tanım uyarsa **en çok koşullu olan** kazanır.
- Sade tanım (yalnızca `item`) adı değiştirilmiş veya özelleştirilmiş eşyaya uymaz.
- İçinde eşya olan kutu ve keseler hiçbir zaman para sayılmaz.

### Sahtecilik

Oyuncular örste kâğıdın adını değiştirebilir. Bu yüzden yalnızca `custom_name`, `enchantments` gibi
hayatta kalma modunda üretilebilen özelliklere dayanan özel paralar için konsola `CAN BE FORGED`
uyarısı yazılır. **`custom_data` kullanın**: oyuncu ne görür ne de üretebilir. Dokuz külçe = bir blok
gibi tariflerde değerler tutmuyorsa (masada para basılabiliyorsa) o da uyarılır.

Paranın değeri `match` koşullarına bağlıdır. Dağıtılmış bir banknotun `custom_data` değerini
değiştirirseniz eski banknotlar geçersiz olur.

### Yaratıcı mod

Yaratıcı moddaki istemci elindeki eşyayı kendisi bildirir ve sunucu buna inanır; değiştirilmiş bir
istemci banknotu ya da içi banknot dolu bir kutuyu uydurabilir. `creative_guard`:

| Değer | Etki |
|---|---|
| `all` (varsayılan) | Hiçbir para eşyası yaratıcı modda oluşturulamaz; sade altın külçe ve blok dahil |
| `custom` | Yalnızca özel paralar engellenir |
| `off` | Koruma yok |

Bu, yaratıcı modu güvenli yapmaz. Yetkili kişi cevher gibi başka yollarla sade altın üretebilir ve
içi para dolu bir kutuyu yerleştirerek çoğaltabilir. Bedrock'ta yaratıcı mod olayı yoktur: özel para
uydurulamaz ama sade altın alınabilir. Yaratıcı modu yalnızca güvendiğiniz kişilere verin.
`allow_creative = false` iken yaratıcı ve izleyici modda banka çalışmaz.

## Menüler

**Java:** Sandık menüsü. İçine hiçbir eşya girmez ve her tıklama iptal edilir. Yatırmak için aşağıdaki
kendi envanterinizdeki paraya tıklanır. Bu sayede menüyü kapatmak, sürüklemek, sayı tuşları, çift
tıklama veya bağlantı kopması para kaybettirecek ya da çoğaltacak bir durum bırakmaz.

**Bedrock:** Yerel formlar. Sandık menüsü Bedrock'ta taklit bir kaptır; dokunmatik ekranda sağ tık ve
shift + tık yoktur. Formlar dokunmatik, kumanda ve farede aynı çalışır, adet kutusu sunar ve hiç eşya
içermez.

### İstemci sürümüne bağlı olanlar

| Özellik | Gereken istemci |
|---|---|
| `/bank` menüsü, komutlar, paranın adı ve açıklaması | Hepsi. Menü yalnızca 1.7.2'de de var olan eşyaları kullanır, diyalog kullanmaz |
| Banknot ve sikke görünümü (`item_model`) | Java 1.21.4+ ve kaynak paketi |
| Formlar | Bedrock |

Eski istemciler banknotu adı ve açıklaması olan bir kâğıt olarak görür. Bu yüzden özel paralara
mutlaka `custom_name` ve `lore` verin; adı olmayanlar için konsola uyarı yazılır. Paranın geçerliliğine
**her zaman sunucudaki eşyaya** bakılarak karar verilir, istemcinin gönderdiğine değil.

### PumboAuth

PumboAuth giriş yapmamış oyuncunun bütün komutlarını engeller, `/bank` de buna dahildir. PumboAuth
yüklenmezse bu koruma da olmaz. `pumpkin.toml` içindeki adı küçük harflidir:
`[plugins.overrides.pumboauth]`. Başlangıç günlüğünde `Loaded pumboauth` satırını görün.

## Kaynak paketi

`resource-pack/physicaleconomy-java.zip` hazırdır: bir sikke, iki banknot, özgün yer tutucu çizimler.
Kendi çiziminiz için `resource-pack/java/assets/physicaleconomy/textures/item/*.png` dosyalarını
değiştirip `python resource-pack/build.py` çalıştırın; zip'i yeniler ve SHA-1 değerini yazar.
Paket biçimi 46–104'tür (1.21.4 – 26.4). Yeni bir banknot için `build.py` içindeki `ITEMS` listesine
satır ekleyin.

1. Zip'i oyuncuların erişebildiği **doğrudan** bir adrese koyun (web sunucusu, nesne deposu, GitHub
   Releases). Dosya paylaşım sitelerinin ara sayfaları çalışmaz.
2. `config.toml`:

   ```toml
   [resource_pack]
   enabled = true
   url = "https://.../physicaleconomy-java.zip"
   sha1 = "build.py'nin yazdığı 40 karakter"
   ```

3. `/bank admin reload`. Oyuncular paketi girişte veya `/bank pack` ile alır.

Zip her değiştiğinde SHA-1'i de güncelleyin, yoksa istemciler eskisini kullanır. Paket istemci
sürümüne bakılmadan gönderilir. 1.21.4'ten eski istemciler onu gösteremez; eski istemcilere izin
veriyorsanız `required = true` yapmayın. Pumpkin'in kendi `[resource_pack.java]` ayarı da
vardır; ikisini birden kullanmayın. Pumpkin'inkinde `force = true` yapmayın, eski istemcileri ayırmaz.

**Bedrock:** Bu eklenti Bedrock'a paket göndermez. Pumpkin'in `[resource_pack.bedrock]` ayarı paket
sunabilir, ama Java paketi Bedrock'ta çalışmaz. Bütün kâğıtların dokusunu değiştiren bir Bedrock paketi
mümkündür; yalnızca banknotu değiştirmek özel eşya kaydı ister ve bu eklenti bunu yapmaz. Bedrock
oyuncuları parayı adından ve açıklamasından tanır.

## Para güvenliği

### İşlem sırası

Her durum, işi yapılmadan **önce** günlüğe yazılır.

**Yatırma**

1. `Prepared`: oyuncu verisine "başladı" işareti konur, eşyalar alınır, "bitti" işareti konur.
   Bir yığın bile beklenenden farklıysa hepsi geri konur.
2. `Crediting`: tutar, işleme özel PVault hesabına (`PhysicalEconomy:tx-<no>`) konur ve oradan oyuncuya
   tek adımda aktarılır.
3. `Credited`: özel hesap silinir.
4. `Settling`: oyuncu verisinin diske yazıldığı kesinleşene kadar kayıt saklanır.

**Çekme**

1. `Prepared`: özel hesap açılır, tutar oyuncudan oraya aktarılır.
2. `Charged`, `Giving`: işaret, eşyalar, işaret.
3. `Refunding`: envantere sığmayan kısım oyuncuya geri aktarılır.
4. `Closing`, `Settling`: özel hesap silinir, kayıt saklanır.

PVault bir isteğin işlenip işlenmediğini sonradan söyleyemez. Özel hesabın bakiyesi bunu gösterir; bu
yüzden yanıtı kaybolan bir istek ikinci kez uygulanmaz. İşaret, envanterle aynı dosyada saklanır;
çökmeden sonra kaydedilmiş envanterin işlemi içerip içermediği buradan anlaşılır.

### Çökmeden sonra

Oyuncu yeniden girdiğinde yarım kalan işlemler tamamlanır:

- Envanter yatırmadan önceki hâline döndüyse eşyalar yeniden alınır.
- Çekilen eşyalar geri dönen envanterde yoksa para hesaba iade edilir.
- Açıklanamayan durum `Review` olarak kalır: `/bank admin journal`. İnceleyip gerekeni elle yaptıktan
  sonra `resolve <no>` yazın. Bu komut para hareketi yapmaz, yalnızca kaydı siler.

İşlem sürerken (yaklaşık iki tik) oyuncunun tıklamaları, eşya atması ve toplaması engellenir.

### Kalan riskler

- **Çökmeden önce el değiştiren para.** Oyuncu para çeker, sandığa koyar, sandığın bölgesi diske
  yazılır, oyuncunun verisi yazılmadan sunucu çökerse: para iade edilir ama sandıktaki de kalır. Bunu
  eklenti göremez. Eklenti her işlemden en geç 60 saniye sonra kayıt ister (`save_after_seconds`);
  `pumpkin.toml` içinde `save_player_cron_interval` değerini de düşürün.
- Pumpkin oyuncu dosyasını yerinde yazar. Tam o anda elektrik kesilirse dosya bozulabilir.
- İşaret ile envanter aynı kayıtta ama ardışık okunur. Araya giren bir işlem ve hemen ardından çökme
  kuramsal olarak yanlış karar verdirebilir.
- `world/`, PVault verisi ve `journal.jsonl` birlikte yedeklenmeli ve **birlikte** geri yüklenmelidir.
- Sunucunun veya başka eklentilerin eşya çoğaltma hataları parayı da çoğaltır.

## Derleme ve test

```sh
cargo build --release      # target/wasm32-wasip3/release/physical_economy.wasm
cargo test -p physical-economy-core --target x86_64-pc-windows-msvc
cargo clippy --release -- -D warnings
```

`core/` sunucudan bağımsız mantığı içerir: eşleştirme, para bozma, günlük, işlem durumları.
`core/tests/transactions.rs` her adımda çökme, bağlantı kopması, kayıp PVault yanıtı ve günlük yazma
hatası denetler. `src/` Pumpkin ve PVault bağlantısıdır.
