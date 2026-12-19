import { existsSync } from "node:fs";
import path from "node:path";

/**
 * Builds the Broker container image from its staged distribution directory.
 */
export class BrokerImage {
    constructor(paths, toolchain) {
        this.paths = paths;
        this.toolchain = toolchain;
    }

    build() {
        const brokerOutput = path.join(this.paths.distRoot, "broker");
        const dockerfile = path.join(brokerOutput, "Dockerfile");

        if (!existsSync(dockerfile)) {
            throw new Error(`staged Broker Dockerfile was not found: ${dockerfile}`);
        }

        const docker = this.toolchain.findExecutable("docker", ["--version"]);
        if (!docker) {
            throw new Error(
                "Docker CLI was not found; install Docker or run with --skip-docker",
            );
        }

        const buildContext = path.relative(brokerOutput, this.paths.root) || ".";

        this.toolchain.run(
            docker,
            [
                "build",
                "--file",
                dockerfile,
                "--tag",
                "nictus-broker:latest",
                buildContext,
            ],
            { cwd: brokerOutput },
        );
    }
}
