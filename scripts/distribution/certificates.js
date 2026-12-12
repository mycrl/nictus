import { existsSync } from "node:fs";
import { copyFile, mkdir, rm, writeFile } from "node:fs/promises";
import path from "node:path";
import process from "node:process";

/**
 * Generates the development CA and broker certificate staged into a build.
 *
 * The CA private key exists only while signing the broker certificate and is
 * deleted before this class returns. The broker and agent outputs therefore
 * retain only the material they need at runtime.
 */
export class DevelopmentCertificates {
    constructor(root, toolchain) {
        this.root = root;
        this.toolchain = toolchain;
    }

    /**
     * Stages certificates for broker and, when present, agent distributions.
     */
    async stage(brokerOutput, agentOutput) {
        const certificateDirectory = path.join(brokerOutput, "certs");
        const caCertificate = path.join(certificateDirectory, "broker-ca.pem");
        const caPrivateKey = path.join(certificateDirectory, "broker-ca-key.pem");
        const certificateSerial = path.join(certificateDirectory, "broker-ca.srl");
        const certificateRequest = path.join(certificateDirectory, "broker.csr");
        const certificateExtensions = path.join(certificateDirectory, "broker-ext.cnf");
        const certificate = path.join(certificateDirectory, "broker.pem");
        const privateKey = path.join(certificateDirectory, "broker-key.pem");

        await mkdir(certificateDirectory, { recursive: true });

        const openssl = this.findOpenSsl();
        const environment = this.commandEnvironment();
        try {
            this.toolchain.run(
                openssl,
                [
                    "req",
                    "-x509",
                    "-newkey",
                    "rsa:2048",
                    "-sha256",
                    "-nodes",
                    "-days",
                    "825",
                    "-subj",
                    "/CN=Nictus Development CA",
                    "-addext",
                    "basicConstraints=critical,CA:TRUE",
                    "-addext",
                    "keyUsage=critical,keyCertSign,cRLSign",
                    "-keyout",
                    caPrivateKey,
                    "-out",
                    caCertificate,
                ],
                {
                    env: environment,
                },
            );

            this.toolchain.run(
                openssl,
                [
                    "req",
                    "-new",
                    "-newkey",
                    "rsa:2048",
                    "-sha256",
                    "-nodes",
                    "-subj",
                    "/CN=localhost",
                    "-keyout",
                    privateKey,
                    "-out",
                    certificateRequest,
                ],
                {
                    env: environment,
                },
            );

            await writeFile(
                certificateExtensions,
                [
                    "basicConstraints=critical,CA:FALSE",
                    "keyUsage=critical,digitalSignature,keyEncipherment",
                    "extendedKeyUsage=serverAuth",
                    "subjectAltName=DNS:localhost,IP:127.0.0.1",
                    "",
                ].join("\n"),
            );

            this.toolchain.run(
                openssl,
                [
                    "x509",
                    "-req",
                    "-in",
                    certificateRequest,
                    "-CA",
                    caCertificate,
                    "-CAkey",
                    caPrivateKey,
                    "-CAserial",
                    certificateSerial,
                    "-CAcreateserial",
                    "-days",
                    "825",
                    "-sha256",
                    "-extfile",
                    certificateExtensions,
                    "-out",
                    certificate,
                ],
                {
                    env: environment,
                },
            );
        } finally {
            await Promise.all(
                [caPrivateKey, certificateRequest, certificateExtensions, certificateSerial].map(
                    (temporary) => rm(temporary, { force: true }),
                ),
            );
        }

        const certificates = {
            brokerCertificate: this.relativePath(certificate),
            brokerPrivateKey: this.relativePath(privateKey),
            brokerCaCertificate: this.relativePath(caCertificate),
            agentCaCertificate: undefined,
        };

        if (agentOutput) {
            const agentCertificateDirectory = path.join(agentOutput, "certs");
            const agentCaCertificate = path.join(agentCertificateDirectory, "broker-ca.pem");

            await mkdir(agentCertificateDirectory, { recursive: true });
            await copyFile(caCertificate, agentCaCertificate);
            certificates.agentCaCertificate = this.relativePath(agentCaCertificate);
        }

        return certificates;
    }

    findOpenSsl() {
        if (process.platform === "win32") {
            const gitOpenSsl = this.findGitOpenSsl();
            if (gitOpenSsl) {
                return gitOpenSsl;
            }
        }

        const executable =
            this.toolchain.findExecutable("openssl.exe", ["version"]) ??
            this.toolchain.findExecutable("openssl", ["version"]);
        if (executable) {
            return executable;
        }

        throw new Error(
            "OpenSSL was not found; install OpenSSL or use the OpenSSL bundled with Git for Windows",
        );
    }

    findGitOpenSsl() {
        const git =
            this.toolchain.findExecutablePath("git.exe") ??
            this.toolchain.findExecutablePath("git");
        const execPath = git && this.toolchain.capture(git, ["--exec-path"], { encoding: "utf8" });
        if (execPath?.status === 0) {
            const candidate = path.resolve(
                execPath.stdout.trim(),
                "..",
                "..",
                "..",
                "usr",
                "bin",
                "openssl.exe",
            );

            if (existsSync(candidate)) {
                return candidate;
            }
        }

        return undefined;
    }

    relativePath(target) {
        return path.relative(this.root, target).replaceAll("\\", "/");
    }

    commandEnvironment() {
        const environment = { ...process.env };
        if (environment.OPENSSL_CONF && !existsSync(environment.OPENSSL_CONF)) {
            delete environment.OPENSSL_CONF;
        }

        return environment;
    }
}
