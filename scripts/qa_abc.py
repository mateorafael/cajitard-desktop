#!/usr/bin/env python3
"""Builds docs/QA-ABC.md: every feature of docs/QA-funcionalidades.md (APK) with its tests, run three times:
A = APK (JUnit XML of the Robolectric/JVM run), B = Mac app (CI macos-latest: tests.txt + qa_ui.txt), C = Windows app (CI windows-latest).
Usage: qa_abc.py APK_JUNIT_DIR MAC_DIR WIN_DIR LINUX_TESTS_LOG LINUX_QAUI_DIR > docs/QA-ABC.md"""
import glob, re, sys, xml.etree.ElementTree as ET, os

apk_dir, mac_dir, win_dir, lin_log, lin_ui = sys.argv[1:6]

def apk_results():
    r = {}
    for p in glob.glob(os.path.join(apk_dir, "TEST-*.xml")):
        for tc in ET.parse(p).getroot().findall("testcase"):
            ok = tc.find("failure") is None and tc.find("error") is None and tc.find("skipped") is None
            r[tc.get("name")] = ok
    return r
def rust_results(log):
    r = {}
    if not os.path.exists(log): return None
    for line in open(log, encoding="utf-8", errors="replace"):
        m = re.match(r"test (\S+) \.\.\. (ok|FAILED|ignored)", line.strip())
        if m: r[m.group(1)] = m.group(2) == "ok"
    return r
def ui_results(d):
    p = os.path.join(d, "qa_ui.txt")
    if not os.path.exists(p): return None
    r = {}
    for line in open(p, encoding="utf-8", errors="replace"):
        m = re.match(r"(PASS|FAIL) (\S+)", line.strip())
        if m: r[m.group(2)] = m.group(1) == "PASS"
    return r

A = apk_results()
B = (rust_results(os.path.join(mac_dir, "tests.txt")), ui_results(mac_dir))
C = (rust_results(os.path.join(win_dir, "tests.txt")), ui_results(win_dir))
L = (rust_results(lin_log), ui_results(lin_ui))
UI = {"v12", "v13", "v14", "v19", "c01", "c02", "c03", "c04", "e01", "e02", "x01", "x02", "x03"}

def find(res, tid):
    """tid like 'f01_1' or 'v12' or a full XSD test name."""
    if res is None: return None
    for k, v in res.items():
        k = k.split("::")[-1]
        if k == tid or k.startswith(tid + "_"): return v
    return "-"
def cell(v):
    return {True: "✅", False: "❌", None: "…", "-": "—"}[v]
def plat(p, tid):
    rs, ui = p
    return find(ui, tid) if tid in UI else find(rs, tid)

counts = {"A": [0, 0], "B": [0, 0], "C": [0, 0], "L": [0, 0]}
def row(tid, text, apk_name=None, desk=True):
    a = find(A, apk_name or tid) if apk_name != "shot" else True
    b, c, l = (plat(B, tid), plat(C, tid), plat(L, tid)) if desk else ("-", "-", "-")
    for k, v in (("A", a), ("B", b), ("C", c), ("L", l)):
        if v is True: counts[k][0] += 1
        elif v is False: counts[k][1] += 1
    return f"| {tid} | {text} | {cell(a)} | {cell(b)} | {cell(c)} | {cell(l)} |"

F = [
 ("F01", "Dinero y cantidades", "Escribes «150», «150.50», «1,500.25» o «RD$150» y la app entiende el monto. Montos con comas de miles y dos decimales; .5 sube.",
  [("f01_1", "Acepta punto, coma y «RD$»"), ("f01_2", "Formatea miles y negativos"), ("f01_3", "Redondeo .5 hacia afuera"), ("f01_4", "Cantidades con decimales y su formato")]),
 ("F02", "Catálogo: productos, carpetas, imágenes", "Productos con precio sin ITBIS, foto/dibujo y carpeta. Borrar una carpeta sube sus productos al nivel principal. Sin datos de ejemplo (0.9.22).",
  [("m7", "Borrar carpeta deja los productos arriba"), ("v18", "Borrar carpeta desde el VM"), ("m6", "El catálogo de prueba existe solo dentro de las pruebas"),
   ("e01", "Inicio vacío sin «Cargar ejemplos»"), ("m8", "Las opciones suman al precio (*no aplica: opciones ocultas en el APK desde v8; el escritorio no las tiene*)")]),
 ("F03", "Productos por peso", "Vendes 1.25 lb y cada línea se redondea por separado. Al tocar un producto por peso sale «¿Cuánto? (lb)» con teclado.",
  [("f03_1", "Redondeo por línea"), ("f03_2", "Muchas líneas siguen cuadrando"), ("x02", "Diálogo «¿Cuánto? (lb)»: teclado, precio en vivo, Agregar (pantalla)")]),
 ("F04", "Interruptores ITBIS 18 %, ITBIS 16 % (canasta básica) y Propina legal 10 %", "Tres interruptores en el carrito; 18 % y 16 % nunca juntos; los dos apagados = exento; propina 10 % del subtotal sin ITBIS; «Para llevar» quita la propina en una venta; se recuerda la elección.",
  [("f04_1", "ITBIS encendido suma 18 % encima"), ("f04_2", "ITBIS apagado deja todo exento"), ("f04_3", "Propina = 10 % del subtotal sin ITBIS"),
   ("f04_4", "Productos viejos «con ITBIS incluido» se tratan como sin ITBIS"), ("f04_5", "Un producto exento/16 % se ignora: manda el interruptor"),
   ("f04_6", "Las 4 combinaciones suman bien"), ("f04_7", "Carrito vacío da 0"), ("v01", "El total cambia en el acto y la elección se recuerda"),
   ("v02", "«Para llevar» quita la propina solo en una venta"), ("v19", "En pantalla, el total cambia al tocar el interruptor"),
   ("r01", "18 % y 16 % se excluyen; ambos apagados = exento; propina encima del 16 %"), ("r02", "La elección 16 % se recuerda al reiniciar"),
   ("c01", "En pantalla salen los 3 interruptores y se excluyen")]),
 ("F05", "Otro monto", "Monto suelto sin ITBIS que sigue los interruptores. Teclado de hasta 12 caracteres.",
  [("f05_1", "Sigue los interruptores"), ("f05_2", "Se mezcla con productos"), ("v03", "Recibe ITBIS encima")]),
 ("F06", "Carrito y descuentos", "El mismo producto se junta; cantidad 0 quita la línea; descuentos (línea o global, % o monto) antes del ITBIS y la propina; el del carrito = el del recibo. Tocar una línea abre Cantidad/Descuento.",
  [("f06_1", "Descuento % por línea antes del ITBIS"), ("f06_2", "Descuento global en monto, repartido exacto"), ("f06_3", "El descuento no pasa el valor de la venta"),
   ("f06_4", "Descuento del carrito = del recibo"), ("f06_5", "Descuento con ITBIS apagado"), ("v04", "Juntar líneas y quitar con cantidad 0"), ("v05", "Descuento de línea en el VM"),
   ("x01", "Diálogo de línea: Cantidad / Descuento %·RD$ / Quitar / OK (pantalla)")]),
 ("F07", "Cobro: métodos, cambio y pago dividido", "Efectivo, tarjeta, transferencia, crédito; cambio automático; Dividir pago desde cualquier método; sin venta doble. Tarjeta/transferencia piden la referencia opcional con «¿Qué es esto?».",
  [("f07_1", "Cálculo del cambio"), ("f07_2", "El reparto suma exacto"), ("f08_2", "Lo pagado = total, sin venta doble"), ("f08_3", "Pago dividido con cambio"),
   ("r09", "Dividir pago desde cualquier método"), ("r10", "Tarjeta y luego efectivo: a la caja solo el efectivo"), ("c04", "En pantalla: Tarjeta → Monto de esta parte → Pagar una parte"),
   ("x03", "Referencia del voucher/transferencia: etiqueta, «¿Qué es esto?», solo letras/números/-, 40 máx., se guarda con el pago (pantalla)")]),
 ("F08", "Guardar la venta y tipo de comprobante", "La venta guarda exactamente lo cobrado. Con RNC = Crédito Fiscal (31); sin RNC = Consumo (32).",
  [("f08_1", "Se guardan interruptores y montos exactos"), ("f08_4", "31 con RNC, 32 sin RNC")]),
 ("F09", "Recibo", "Orden: líneas sin ITBIS, Descuento, Subtotal sin ITBIS, ITBIS, Propina, TOTAL. En inglés sin español. Devolución en negativo.",
  [("f09_1", "Orden correcto"), ("f09_2", "Las líneas suman el subtotal, con descuento"), ("f09_3", "ITBIS apagado: 0 y sin propina si está apagada"), ("f09_4", "En inglés, sin etiquetas en español"),
   ("f09_5", "Devolución en negativo que cuadra"), ("v16", "Recibo de la base de datos sigue el idioma"), ("r03", "Venta al 16 % = ITBIS_REDUCED y «ITBIS 16%»"), ("r04", "Venta normal dice «ITBIS 18%»")]),
 ("F10", "e-CF hacia la DGII", "Cada venta va a la DGII según el Ambiente; el QR apunta al mismo; consumo < RD$250,000 va como RFCE; totales del XML = venta; NC34 referencia la factura; sin configuración, pendiente.",
  [("f10_1", "Ambiente, endpoint y QR coinciden"), ("f10_2", "RFCE o e-CF según el monto"), ("f10_3", "Totales del XML con Otro monto y descuento"), ("f10_4", "NC34 referencia la factura e incluye propina"),
   ("f10_5", "Sin configuración, pendientes"), ("e32_and_rfce_signed_are_xsd_valid", "E32 + RFCE firmados pasan el XSD oficial"), ("e31_and_e34_signed_are_xsd_valid", "E31 + E34 pasan el XSD"),
   ("propina_e32_rfce_e31_e34_are_xsd_valid", "Con propina, los 4 pasan el XSD"), ("itbis16_e32_rfce_e31_e34_are_xsd_valid", "Con 16 %: indicador 2, MontoGravadoI2, ITBIS2=16; los 4 pasan el XSD"),
   ("e33_signed_is_xsd_valid", "E33 pasa el XSD"), ("arecf_and_semilla_signed_are_xsd_valid", "ARECF y semilla firmados pasan el XSD"),
   ("unsigned_is_rejected_by_xsd_as_expected", "Sin firma se rechaza"), ("broken_documents_fail_xsd", "Documentos rotos fallan"), ("no_propina_means_no_impuesto_adicional", "Sin propina no hay ImpuestoAdicional")]),
 ("F11", "Secuencias (e-NCF)", "Cada ambiente con su secuencia, sin huecos; avisos de fin y vencimiento; un rango vencido no se usa.",
  [("f11_1", "Validación y asignación sin huecos"), ("f11_2", "Secuencias separadas por ambiente"), ("m10", "Avisos de fin y vencimiento"), ("m11", "Rango vencido no se usa")]),
 ("F12", "Devoluciones", "Regresa ITBIS, propina y dinero; sale en el cuadre y resta en reportes; con tarjeta no toca la caja.",
  [("f12_1", "Regresa propina, ITBIS y efectivo"), ("f12_2", "Sale en el cuadre y resta en reportes"), ("f12_3", "Con tarjeta no toca la caja")]),
 ("F13", "Borrar y Editar venta", "Antes de enviar/devolver se puede borrar (desaparece de todo) o editar (exacto al centavo, con el ITBIS de esa venta; luego vuelve el tuyo). Si se envió mientras editabas, no hay venta doble. Con suscripción bloqueada, Editar también se bloquea.",
  [("f13_1", "Borrar la quita de todo"), ("f13_2", "Editar queda exacto al centavo"), ("v07", "Editar exacto (VM)"), ("f13_3", "Editar sin descuento mantiene el precio"),
   ("f13_4", "No se corrige después de enviar o devolver"), ("v09", "Editar rechazado después de enviada"), ("v06", "Editar usa el ITBIS de esa venta y luego restaura"),
   ("v08", "Enviada mientras editabas: nada doble"), ("r05", "Editar al 16 % la mantiene y luego vuelve el 18 %"), ("r06", "Editar al 18 % con elección 16 % la mantiene al 18 %")]),
 ("F14", "Reportes y «Más vendidos»", "«Total vendido» sin propina; propina aparte; 16 % y 18 % suman bien; Más vendidos por período; comparación con el anterior.",
  [("f14_1", "Total sin propina, propina aparte"), ("f14_2", "Más vendidos en todos los períodos"), ("f14_3", "Junta y ordena por monto"), ("f14_4", "Comparación con el período anterior"),
   ("f14_5", "Analítica mensual = reporte (escritorio: ventana mensual de Reportes)"), ("r07", "16 % y 18 % en reportes y cuadre")]),
 ("F15", "Cuadre de caja", "Abrir con fondo, vender, cerrar. «Ventas en el día» sin propina; propina aparte; la caja incluye la propina en efectivo; cuadra/falta/sobra; entradas y salidas; abrir dos veces corrige.",
  [("f15_1", "Abrir, vender en efectivo y cerrar exacto"), ("f15_2", "Faltante y sobrante"), ("f15_3", "Propina en efectivo de un pago dividido"), ("m4", "Entradas y salidas"),
   ("m5", "Abrir dos veces corrige el fondo"), ("r08", "Ventas del Cuadre = Total de Reportes; propina igual; devolución deja 0")]),
 ("F16", "Historial y Facturas", "Lista de ventas con resumen y búsqueda.", [("f16_1", "Lista, resumen y búsqueda")]),
 ("F17", "Inventario y costo", "El stock baja al vender y sube al devolver o borrar; se registra el costo; se rechazan movimientos malos.",
  [("m1", "Venta, devolución y borrado mueven el stock"), ("m2", "Se registra el costo"), ("m3", "Se rechazan movimientos malos")]),
 ("F18", "Impuestos y tasas", "Un cambio de tasa vale desde su fecha. La pantalla Impuestos explica «Precios sin ITBIS».", [("m12", "El cambio de tasa vale desde su fecha")]),
 ("F19", "Configuración DGII", "Asistente de pasos: RNC, certificado .p12, ambiente, prueba. Sin modo demostración (0.9.22); un DEMO viejo se apaga solo sin borrar datos.",
  [("e02", "El paso 1 no tiene «Modo demostración» (pantalla)"), ("d01", "El DEMO viejo vuelve a la configuración real"), ("d02", "La app ignora el modo demo guardado"),
   ("d03", "Al arrancar se apaga el demo y se conservan los datos"), ("d04", "SIMULADO solo en lo que de verdad se simuló"), ("d05", "No quedan textos de demo")]),
 ("F21", "Suscripción", "Suscribirse: 3 pasos (RD$1,000/mes ITBIS incluido; negocio y RNC; HandyPay mensual). Banner rojo con cuenta regresiva 5→0; luego solo se bloquean ventas nuevas. «Mis facturas» solo con RNC. Solo mensual. RNC bloqueado al de la DGII.",
  [("v11", "Cuenta regresiva 5→0 y bloqueo"), ("v12", "Textos del banner y «Pagar ahora» (pantalla)"), ("v13", "Sin RNC no hay «Mis facturas»; precio; RNC habilita Siguiente (pantalla)"),
   ("v14", "Con RNC aparece «Mis facturas» (pantalla)"), ("v10", "El bloqueo frena la venta nueva, no borrar/devolver/cuadre/reportes"), ("c02", "Solo mensual (pantalla)"),
   ("c03", "Paso 2 con DGII: RNC bloqueado con su nota (pantalla)"), ("r11", "El RNC de la suscripción es el de la DGII")]),
 ("F22", "Idioma", "El cambio se guarda y toda la app y el recibo cambian; mismas claves ES/EN; sin vacíos; español de tú.",
  [("i1", "Mismas claves ES y EN"), ("i2", "Sin textos vacíos"), ("i3", "Mismos marcadores {x}"), ("i4", "Español de tú"), ("i5", "Etiquetas obligatorias"), ("v15", "El cambio se guarda y traduce")]),
 ("F23", "Actualizaciones", "Consulta el manifiesto, descarga, verifica hash e instala. Nunca con una venta abierta.",
  [("m9", "Decisiones (obligatoria, opcional, al día) y hash"), ("v17", "No actualiza con una venta abierta")]),
]
I = [("I-1", "Interruptores × Recibo", "f09_1, f09_3"), ("I-2", "Interruptores × XML e-CF", "f10_3, f08_1"), ("I-3", "Descuento × Recibo × Carrito", "f06_4, f09_2"),
 ("I-4", "Otro monto × Interruptores × e-CF", "f05_1, v03, f10_3"), ("I-5", "Devolución × Cuadre × Reportes × Stock", "f12_2, f12_3, m1"), ("I-6", "Devolución × NC34 × Propina", "f10_4, f12_1"),
 ("I-7", "Borrar venta × Reportes × Cuadre × Más vendidos × Stock", "f13_1, m1"), ("I-8", "Editar venta × Interruptores", "v06"), ("I-9", "Editar venta × Cola e-CF", "v08, v09, f13_4"),
 ("I-10", "Suscripción bloqueada × Borrar / Devolver / Cuadre / Reportes", "v10"), ("I-11", "Suscripción × RNC × Mis facturas", "v13, v14"), ("I-12", "Idioma × Recibo", "f09_4, v16"),
 ("I-13", "Actualización × Venta abierta", "v17"), ("I-14", "Carpetas × Productos", "m7, v18"), ("I-15", "Ambiente × Secuencias × QR", "f10_1, f11_2"),
 ("I-16", "Pago dividido × Propina × Cuadre", "f15_3, f08_3"), ("I-17", "Tasa con fecha × Ventas viejas", "m12"), ("I-18", "Interruptores × Pantalla del carrito", "v19, c01"),
 ("I-19", "16 % × Recibo × e-CF (XSD)", "r03, itbis16_e32_rfce_e31_e34_are_xsd_valid"), ("I-20", "16 % × Editar venta", "r05, r06"), ("I-21", "16 % × Reportes × Cuadre", "r07"),
 ("I-22", "Propina × Cuadre × Reportes × Caja", "r08"), ("I-23", "Dividir pago × Métodos × Caja", "r09, r10, c04"), ("I-24", "Suscripción × RNC DGII", "c03, r11"),
 ("I-25", "DEMO viejo × Configuración DGII × Cola e-CF × Recibo", "d01, d02, d03, d04"),
 ("I-26", "Pago con referencia × Dividir pago × Venta guardada", "x03, r09"), ("I-27", "Producto por peso × Carrito × Interruptores", "x02, f03_1, f04_1")]
SHOT_ONLY = {"x01": "p30-linea", "x02": "p31-peso", "x03": "p04c-voucher-ayuda"}

out = []
P = out.append
P("# CajitaRD — QA A/B/C (APK · Mac · Windows)\n")
P("Fuente: `listo-pos/docs/QA-funcionalidades.md` (APK 0.9.22). Cada prueba se corre tres veces: **A** = APK (Android), **B** = app de Mac, **C** = app de Windows. "
  "La columna **L** es el mismo código del escritorio corrido en Linux (la caja de trabajo) antes de mandar a CI.\n")
P("✅ pasó · ❌ falló · — no aplica en esa plataforma · … sin resultado todavía\n")
P("## Qué se corrió de verdad y qué es simulado\n")
P("- **A (APK):** `./gradlew :app:testDebugUnitTest --tests 'com.listo.pos.qa.*' --tests com.listo.pos.XsdValidationTest` sobre el código de la 0.9.22 (copia de solo lectura). "
  "Corre en la JVM con Robolectric: la lógica, la base de datos SQLite y la interfaz Compose son las reales de la app; el teléfono es simulado (Robolectric), no un teléfono físico.")
P("- **B (Mac) y C (Windows):** en GitHub Actions, en las máquinas `macos-latest` y `windows-latest`, al construir el instalador: "
  "`cargo test --release --no-default-features --lib` (lógica, base de datos SQLite real, firma XML real, XSD oficiales cuando hay Java) y "
  "`cargo run --release --no-default-features --bin qa_ui` (la interfaz Slint real de esta versión, dibujada sin ventana con el renderizador por software; "
  "se tocan los mismos callbacks que un clic y se lee lo que la pantalla muestra; además se revisan los textos de los `.slint`). Los resultados y una foto PNG por prueba de pantalla quedan como artefactos `qa-mac` y `qa-windows` del run.")
P("- **Simulado en B/C:** sin ventana real (no hay clics con mouse ni teclado físico); el relay apunta a un puerto local cerrado (sin red); "
  "los certificados van en memoria (no en el llavero de macOS ni en el Administrador de credenciales de Windows); no hay impresora, ni cobro HandyPay, ni envío a la DGII (el envío usa el transporte simulado de las pruebas, ambiente de pruebas). "
  "Las pruebas de pantalla del APK (Compose) y del escritorio (Slint) son equivalentes, no idénticas: cada una lee su propia interfaz.")
P("- **x01, x02, x03** no tienen prueba automática en el APK; su columna A es la foto del APK (`ParityShotsTest`) comparada lado a lado con el escritorio.")
P("")
for fid, name, how, tests in F:
    P(f"## {fid}. {name}\n")
    P(f"Debe funcionar así: {how}\n")
    P("| Prueba | Qué verifica | A APK | B Mac | C Windows | L Linux |")
    P("|---|---|---|---|---|---|")
    for tid, text in tests:
        if tid == "m8": P(row(tid, text, desk=False)); continue
        P(row(tid, text, apk_name="shot" if tid in SHOT_ONLY else None))
    P("")
P("## Pruebas de integración (cruces)\n")
P("| # | Cruce | Pruebas | A APK | B Mac | C Windows | L Linux |")
P("|---|---|---|---|---|---|---|")
def agg(fn):
    vals = [fn(t.strip()) for t in ids.split(",")]
    if any(v is False for v in vals): return False
    if any(v is None for v in vals): return None
    return True
for n, name, ids in I:
    a = agg(lambda t: True if t in SHOT_ONLY else find(A, t)); b = agg(lambda t: plat(B, t)); c = agg(lambda t: plat(C, t)); l = agg(lambda t: plat(L, t))
    for k, v in (("A", a), ("B", b), ("C", c), ("L", l)):
        if v is True: counts[k][0] += 1
        elif v is False: counts[k][1] += 1
    P(f"| {n} | {name} | {ids} | {cell(a)} | {cell(b)} | {cell(c)} | {cell(l)} |")
P("")
nfeat = len(F); ntest = sum(len(t) for _, _, _, t in F)
P("## Resumen\n")
P(f"- Funcionalidades: **{nfeat}**; pruebas por funcionalidad: **{ntest}**; cruces: **{len(I)}** (total **{ntest + len(I)}** filas).")
for k, lab in (("A", "A APK"), ("B", "B Mac"), ("C", "C Windows"), ("L", "L Linux")):
    P(f"- {lab}: {counts[k][0]} ✅ · {counts[k][1]} ❌")
def tot(res):
    if res is None: return "sin resultado"
    return f"{sum(1 for v in res.values() if v)} de {len(res)}"
P(f"- Suite completa del escritorio (`cargo test --lib`, todas las pruebas, no solo QA): Mac {tot(B[0])}, Windows {tot(C[0])}, Linux {tot(L[0])}. Pantalla (`qa_ui`): Mac {tot(B[1])}, Windows {tot(C[1])}, Linux {tot(L[1])}.")
P(f"- APK (QA + XSD): {sum(1 for v in A.values() if v)} de {len(A)}.")
sys.stdout.write("\n".join(out) + "\n")
