// Test oracle (same checks the Android unit tests run on the JVM): official DGII XSD validation and JDK XMLDSig validation.
// Usage: java tools/EcfCheck.java < jobs   — each line is "xsd<TAB>schema.xsd<TAB>doc.xml" or "dsig<TAB>doc.xml".
// Prints one line per job: "OK", "OK <signer subject>" or "ERR <reason>".
import java.io.*;
import java.nio.file.*;
import java.security.cert.*;
import javax.xml.XMLConstants;
import javax.xml.crypto.dsig.*;
import javax.xml.crypto.dsig.dom.DOMValidateContext;
import javax.xml.parsers.DocumentBuilderFactory;
import javax.xml.transform.stream.StreamSource;
import javax.xml.validation.SchemaFactory;
import org.w3c.dom.*;

public class EcfCheck {
    public static void main(String[] a) throws Exception {
        BufferedReader in = new BufferedReader(new InputStreamReader(System.in, "UTF-8"));
        for (String line; (line = in.readLine()) != null; ) {
            if (line.isBlank()) continue;
            String[] p = line.split("\t");
            try { System.out.println(p[0].equals("xsd") ? xsd(p[1], p[2]) : dsig(p[1])); }
            catch (Exception e) { System.out.println("ERR " + e.toString().replace('\n', ' ')); }
            System.out.flush();
        }
    }
    /** The official XSD text with the one documented in-memory fix (see XsdValidationTest.kt). */
    static String xsd(String schema, String doc) throws Exception {
        String s = Files.readString(Path.of(schema)).replace("\uFEFF", "").replace("(?:", "(").replace("name=\" ", "name=\"");
        var v = SchemaFactory.newInstance(XMLConstants.W3C_XML_SCHEMA_NS_URI).newSchema(new StreamSource(new StringReader(s))).newValidator();
        StringBuilder errs = new StringBuilder();
        v.setErrorHandler(new org.xml.sax.ErrorHandler() {
            public void warning(org.xml.sax.SAXParseException e) {}
            public void error(org.xml.sax.SAXParseException e) { errs.append(e.getLineNumber()).append(':').append(e.getColumnNumber()).append(' ').append(e.getMessage()).append(" | "); }
            public void fatalError(org.xml.sax.SAXParseException e) { errs.append("FATAL ").append(e.getMessage()).append(" | "); }
        });
        v.validate(new StreamSource(new StringReader(Files.readString(Path.of(doc)))));
        return errs.length() == 0 ? "OK" : "ERR " + errs;
    }
    static String dsig(String doc) throws Exception {
        var f = DocumentBuilderFactory.newInstance(); f.setNamespaceAware(true);
        Document d = f.newDocumentBuilder().parse(new File(doc));
        Node sig = d.getElementsByTagNameNS(XMLSignature.XMLNS, "Signature").item(0);
        if (sig == null) return "ERR no signature";
        Node x = ((Element) sig).getElementsByTagNameNS(XMLSignature.XMLNS, "X509Certificate").item(0);
        X509Certificate cert = (X509Certificate) CertificateFactory.getInstance("X.509")
            .generateCertificate(new ByteArrayInputStream(java.util.Base64.getMimeDecoder().decode(x.getTextContent())));
        var ctx = new DOMValidateContext(cert.getPublicKey(), sig);
        boolean ok = XMLSignatureFactory.getInstance("DOM").unmarshalXMLSignature(ctx).validate(ctx);
        return ok ? "OK " + cert.getSubjectX500Principal().getName() : "ERR invalid";
    }
}
