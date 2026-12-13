// Prints who signed an APK, per signature scheme, for check-apk-signature.sh.
// `apksigner verify --print-certs` doesn't name the v2 signer separately,
// accepts a v3.2 hybrid block whose lineages start at an unrelated key, and
// `apksigner lineage` can't read v3.2 lineages, so this asks apksig itself.
//
// Run with apksigner.jar from build-tools 37 on the class path, on JDK 24
// or later (ML-DSA):
//   java -cp .../build-tools/37.0.0/lib/apksigner.jar ApkSigners.java APK
//
// Verifies for every platform from API 24 up (so v2 is checked too) and
// prints SHA-256 certificate digests in lowercase hex:
//   verified <true|false>
//   error <message>           one line per verification error
//   v2 <cert>                 one line per v2 signer
//   v3 <cert>                 one line per v3.0 signer
//   classical <cert> lineage <cert>... rollback <true|false>
//   pqc <cert> lineage <cert>... rollback <true|false>
// The two hybrid lines appear only with a verified v3.2 block. A lineage
// lists the oldest certificate first, "-" stands for no lineage, and
// "rollback" is the capability the oldest certificate holds.

import com.android.apksig.ApkVerifier;
import com.android.apksig.SigningCertificateLineage;
import java.io.File;
import java.security.MessageDigest;
import java.security.cert.X509Certificate;
import java.util.HexFormat;
import java.util.List;

public class ApkSigners {
    public static void main(String[] args) throws Exception {
        if (args.length != 1) {
            System.err.println("usage: ApkSigners APK");
            System.exit(2);
        }
        ApkVerifier.Result result = new ApkVerifier.Builder(new File(args[0]))
            .setMinCheckedPlatformVersion(24)
            .build()
            .verify();
        System.out.println("verified " + result.isVerified());
        for (ApkVerifier.IssueWithParams error : result.getAllErrors()) {
            System.out.println("error " + error);
        }
        for (ApkVerifier.Result.V2SchemeSignerInfo signer : result.getV2SchemeSigners()) {
            System.out.println("v2 " + sha256(signer.getCertificate()));
        }
        for (ApkVerifier.Result.V3SchemeSignerInfo signer : result.getV3SchemeSigners()) {
            System.out.println("v3 " + sha256(signer.getCertificate()));
        }
        ApkVerifier.Result.V32SchemeSignerInfo hybrid = result.getV32SchemeSigner();
        if (result.isVerifiedUsingV32Scheme() && hybrid != null) {
            System.out.println(hybridLine("classical", hybrid.getClassicalSignerInfo()));
            System.out.println(hybridLine("pqc", hybrid.getPqcSignerInfo()));
        }
    }

    private static String hybridLine(String role, ApkVerifier.Result.V3SchemeSignerInfo signer) throws Exception {
        StringBuilder line = new StringBuilder(role).append(' ').append(sha256(signer.getCertificate()))
            .append(" lineage");
        SigningCertificateLineage lineage = signer.getSigningCertificateLineage();
        if (lineage == null) {
            return line.append(" - rollback false").toString();
        }
        List<X509Certificate> certs = lineage.getCertificatesInLineage();
        for (X509Certificate cert : certs) {
            line.append(' ').append(sha256(cert));
        }
        boolean rollback = lineage.getSignerCapabilities(certs.get(0)).hasRollback();
        return line.append(" rollback ").append(rollback).toString();
    }

    private static String sha256(X509Certificate cert) throws Exception {
        return HexFormat.of().formatHex(MessageDigest.getInstance("SHA-256").digest(cert.getEncoded()));
    }
}
