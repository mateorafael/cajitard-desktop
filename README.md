# CajitaRD para Windows y Mac

Clon de escritorio de la app Android **CajitaRD** (com.listo.pos), escrito en Rust.

- **UI:** [Slint](https://slint.dev) 1.18 (declarativo, parecido a Jetpack Compose). Mismos colores, iconos (Material Symbols Rounded), fuentes (Roboto) y textos (es-DO con tú / English) que la app Android. Los textos salen de `I18n.kt` con `tools/i18n_from_kotlin.py`.
- **Lógica:** port 1:1 de Kotlin. `src/core` (dinero, ITBIS en los dos modos de precio, propina legal 10%, descuentos) y `src/data` (SQLite con las mismas migraciones 001–009, checkout idempotente, cola e-CF con espera de 30 min, importar catálogo .zip). Los tests unitarios se portaron con los mismos valores esperados (`cargo test --no-default-features --lib`).
- **Datos:** SQLite local. Windows: `%APPDATA%\CajitaRD\CajitaRD\data`. Mac: `~/Library/Application Support/do.CajitaRD.CajitaRD`. Para usar otra carpeta, define `CAJITARD_DATA`.

## Licencia de Slint

Usamos la **Slint Royalty-free Desktop, Mobile and Web Applications License 2.0**. Permite distribuir apps comerciales de escritorio gratis si se muestra la atribución. Cumplimos con el widget `AboutSlint` en *Menú → Acerca de CajitaRD*. Roboto: SIL OFL 1.1 (`ui/fonts/OFL-Roboto.txt`). Material Symbols: Apache 2.0.

## Instalar (sin firma de código)

Los instaladores no están firmados porque no pagamos certificados. Es normal ver un aviso la primera vez.

**Windows:** abre `CajitaRD-x.y.z-windows-x64-setup.exe`. Si sale *"Windows protegió su PC"* (SmartScreen), toca **Más información → Ejecutar de todas formas**. Se instala solo para tu usuario, sin pedir administrador, y crea accesos en el menú Inicio y el escritorio. También hay un `.zip` portable.

**Mac:** abre el `.dmg` y arrastra **CajitaRD** a **Aplicaciones**. La primera vez, haz **clic derecho (o Control+clic) → Abrir → Abrir**. En macOS 15 o más nuevo: intenta abrirla una vez, luego ve a **Ajustes del Sistema → Privacidad y seguridad → "Abrir de todas formas"**. Otra opción, en Terminal: `xattr -dr com.apple.quarantine /Applications/CajitaRD.app`. Es universal (Apple Silicon e Intel) y requiere macOS 11 o más nuevo.

## Importar productos

*Menú → Importar productos* (o el botón en la pantalla vacía) y escoge el `.zip` del catálogo (`catalog.json` + `fotos/`), el mismo formato que en Android. Re-importar actualiza por SKU y no duplica. También funciona desde la línea de comandos: `CajitaRD catalogo.zip`.

## Desarrollo

```sh
cargo run                                  # app con ventana (winit + femtovg)
cargo test --no-default-features --lib     # tests de lógica (sin ventana)
cargo run --no-default-features --bin screens -- screens catalogo.zip   # capturas sin pantalla (renderer por software)
cargo run --no-default-features --bin qa_ui -- qa-ui    # QA de pantalla (v12–v14, v19, c01–c04, e01, e02, x01–x03), PNG por prueba
cargo run --no-default-features --bin parity -- par    # las mismas pantallas que ParityShotsTest del APK, para comparar lado a lado
```

QA A/B/C: `docs/QA-ABC.md` (cada prueba del APK corrida en APK, Mac y Windows). Se regenera con `scripts/qa_abc.py` a partir de los
resultados JUnit del APK y de los artefactos `qa-mac` / `qa-windows` del CI.

Linux necesita `libfontconfig1-dev` para compilar.

## CI y publicación

`.github/workflows/ci.yml`:
- **Cada push:** tests en Linux.
- **Tags `v*` (o manual):** build de Windows (instalador NSIS + zip portable), con la QA (`cargo test` + `qa_ui`) corrida en Windows (artefacto `qa-windows`).
- **Tags `v*` solamente:** build de macOS (universal `.dmg`, firma ad-hoc), con la QA corrida en Mac (artefacto `qa-mac`). macOS gasta 10x minutos en repos privados.

Los binarios se publican gratis en el Worker de Cloudflare (`cajitard-relay`) junto al APK. El manifiesto es `https://cajitard-relay.cajitard.workers.dev/app/desktop.json`.

## Estado

**Fase 1 (lista):**
- vender, carpetas y productos con fotos
- carrito con ITBIS en los dos modos y propina legal con "Quitar propina (para llevar)"
- Otro monto
- cobrar con efectivo/tarjeta/transferencia/crédito, devuelta, descuento global, RNC y pago dividido
- recibo (vista previa, copiar texto)
- importar catálogo .zip
- Acerca de

**Fase 2 (lista, 0.2.0):**
- Facturas: lista con filtros (período, estado, tipo, búsqueda), detalle, Editar/Borrar dentro del tiempo para corregir (30 min), PDF y Excel
- Devoluciones (desde Ventas o desde la factura), con la propina devuelta
- Cuadre de caja: abrir, ventas del día, propina del día, devoluciones, cerrar, imprimir y copiar
- Reportes por período con gráficas, PDF y Excel
- Editar productos y tipos (carpetas), con foto desde la computadora
- Ajustes (idioma, propina legal, textos del recibo, tiempo para corregir) e Impuestos (explicación y cambio de tasa)
- Impresión: impresora del sistema, ESC/POS por USB (RAW) y por red (puerto 9100), 58/80 mm

**Fase 3 (lista, 0.3.0):**
- Asistente DGII de 13 pasos (Menú → Configurar DGII), igual al de Android: camino directo primero, explicado fácil
- e-CF completo, portado 1:1 con los mismos tests: firma XMLDSig, validación XSD oficial, semilla/token, E31/E32/E33/E34, RFCE (resumen de consumo < RD$250 000), espera de 30 min antes de enviar, envío directo o por el relay (ambiente TEST)
- El certificado (.p12) y los tokens se guardan en el llavero del sistema (Credential Manager en Windows, Keychain en Mac); nunca en archivos
- QR de la DGII y código de seguridad en el recibo y en la factura
- Logo del negocio en el recibo (imagen ESC/POS, 256 px en 58 mm / 384 px en 80 mm)
- Tests: `cargo test --no-default-features --lib` (usa `java tools/EcfCheck.java` como oráculo de XSD y XMLDSig). Prueba local del relay: `cargo build --no-default-features --example relay_e2e && node tools/relay-e2e.mjs ../cajitard-relay`

**Fase 4 (lista, 0.4.0):**
- Impresora de etiquetas 4" (RP425 / RP4xx): el trabajo sale en TSPL y ZPL, por USB (modo Térmica USB) o por la red (puerto 9100). No hay Bluetooth en la versión de escritorio.
- Letra de factura a tamaño normal, nombres largos en dos líneas, logo de 128 px en etiquetas (256/384 en ESC/POS)
- El QR deja el espacio según su tamaño real
- Cada línea del recibo y de la factura sale sin ITBIS; después van Subtotal sin ITBIS, ITBIS, Propina legal 10% y TOTAL

**0.5.x (igual al APK 0.9.22):**
- Interruptores ITBIS 18 % / 16 % (canasta básica) / Propina legal 10 %, Dividir pago desde cualquier método, propina aparte en Cuadre y Reportes, Suscripción solo mensual, RNC del paso 2 = el de la DGII, sin datos de ejemplo ni modo demostración
- Tocar una línea del carrito abre Cantidad / Descuento; los productos por peso preguntan «¿Cuánto? (lb)»
- Referencia del voucher / transferencia con «¿Qué es esto?» y su dibujo
- «Ayuda con configuración» abre la misma guía PDF del APK (publicada en el relay; necesita internet)

**Pendiente:**
- Verificar contra la DGII real (TESTECF/CERTECF) con un certificado de verdad
- La impresora del sistema imprime el recibo como texto (sin imagen de QR ni logo); las térmicas ESC/POS y las de etiquetas (USB o red) sí los imprimen
- dibujitos para productos, cámara, pantalla de ayuda
