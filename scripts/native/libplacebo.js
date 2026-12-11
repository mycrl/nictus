import { existsSync } from "node:fs";
import { copyFile, cp, mkdir, readFile, symlink, writeFile } from "node:fs/promises";
import path from "node:path";
import process from "node:process";

import { LIBPLACEBO_VERSION, VCPKG_TRIPLET } from "./versions.js";

/**
 * Prepares vcpkg shader dependencies and the static libplacebo installation.
 */
export class LibplaceboDependency {
    constructor(paths, toolchain, filesystem) {
        this.paths = paths;
        this.toolchain = toolchain;
        this.filesystem = filesystem;
    }

    async setup() {
        if (await this.usable()) {
            console.log(`libplacebo: ${this.paths.libplaceboInstallDir}`);

            return;
        }

        const vcpkgRoot = await this.ensureVcpkg();
        const vcpkgInstalled = path.join(vcpkgRoot, "installed", VCPKG_TRIPLET);
        const vcpkgHostTools = path.join(vcpkgRoot, "installed", "x64-windows", "tools");
        const vcpkgInstalledLink = path.join(
            this.paths.convertThirdPartyDir,
            "vcpkg-static-installed",
        );

        if (!existsSync(vcpkgInstalledLink)) {
            await symlink(
                vcpkgInstalled,
                vcpkgInstalledLink,
                process.platform === "win32" ? "junction" : "dir",
            );
        }

        const libplaceboPkgConfigDir = path.join(
            this.paths.convertThirdPartyDir,
            "vcpkg-pkgconfig",
        );

        const pkgConfig = path.join(vcpkgHostTools, "pkgconf", "pkgconf.exe");
        const shadercPc = path.join(vcpkgInstalled, "lib", "pkgconfig", "shaderc.pc");
        const spirvCrossPc = path.join(vcpkgInstalled, "lib", "pkgconfig", "spirv-cross-c.pc");

        if (!existsSync(shadercPc) || !existsSync(spirvCrossPc)) {
            await mkdir(vcpkgRoot, { recursive: true });
            this.toolchain.run(
                "vcpkg.exe",
                [
                    "install",
                    `shaderc:${VCPKG_TRIPLET}`,
                    `spirv-cross:${VCPKG_TRIPLET}`,
                    "--disable-metrics",
                ],
                { env: this.toolchain.toolEnvironment([vcpkgRoot]) },
            );
        }

        if (!existsSync(pkgConfig)) {
            await mkdir(vcpkgRoot, { recursive: true });
            this.toolchain.run(
                "vcpkg.exe",
                ["install", "pkgconf:x64-windows", "--disable-metrics"],
                { env: this.toolchain.toolEnvironment([vcpkgRoot]) },
            );
        }

        if (!existsSync(path.join(this.paths.libplaceboSourceDir, "meson.build"))) {
            await this.filesystem.removeDirectory(
                this.paths.libplaceboSourceDir,
                this.paths.convertThirdPartyDir,
            );

            this.toolchain.run("git", [
                "clone",
                "--depth",
                "1",
                "--branch",
                LIBPLACEBO_VERSION,
                "https://code.videolan.org/videolan/libplacebo.git",
                this.paths.libplaceboSourceDir,
            ]);
        }

        this.toolchain.run("git", [
            "-C",
            this.paths.libplaceboSourceDir,
            "submodule",
            "update",
            "--init",
            "--depth",
            "1",
        ]);

        await mkdir(libplaceboPkgConfigDir, { recursive: true });
        await writeFile(
            path.join(libplaceboPkgConfigDir, "spirv-cross-c-shared.pc"),
            this.pkgConfigFile(
                "spirv-cross-c-shared",
                "${pcfiledir}/../vcpkg-static-installed",
                "SPIRV-Cross C API provided through vcpkg",
                "1.4.350.1",
                "-lspirv-cross-c -lspirv-cross-core -lspirv-cross-glsl -lspirv-cross-hlsl -lspirv-cross-msl -lspirv-cross-cpp -lspirv-cross-reflect -lspirv-cross-util",
                "include/spirv_cross",
            ),
        );

        await writeFile(
            path.join(libplaceboPkgConfigDir, "shaderc.pc"),
            this.pkgConfigFile(
                "shaderc",
                "${pcfiledir}/../vcpkg-static-installed",
                "Shader compiler provided through vcpkg",
                "2026.2.1",
                "-lshaderc -lglslang -lSPIRV-Tools-opt -lSPIRV-Tools -lshaderc_util",
                "include",
            ),
        );

        const configuredClangCl = this.toolchain.findFirstExisting([
            process.env.CLANG_CL,
            path.join(
                process.env.ProgramFiles ?? "C:\\Program Files",
                "LLVM",
                "bin",
                "clang-cl.exe",
            ),
            "D:\\Program Files\\LLVM\\bin\\clang-cl.exe",
        ]);

        const clangCl = configuredClangCl
            ? path.basename(configuredClangCl)
            : this.toolchain.findExecutable("clang-cl.exe", ["--version"]);
        if (!clangCl) {
            throw new Error("clang-cl was not found; install LLVM and add it to PATH");
        }

        const ninja = await this.toolchain.findNinja();
        if (!ninja) {
            throw new Error("Ninja was not found; add it to PATH");
        }

        const meson = await this.toolchain.findMeson();
        const environment = this.toolchain.toolEnvironment(
            [
                ...ninja.paths,
                path.dirname(pkgConfig),
                configuredClangCl ? path.dirname(configuredClangCl) : undefined,
            ],
            {
                CC: clangCl,
                CXX: clangCl,
                PKG_CONFIG: path.basename(pkgConfig),
                PKG_CONFIG_PATH: libplaceboPkgConfigDir,
            },
        );

        const buildConfig = JSON.stringify({
            compiler: clangCl,
            ninja: ninja.command,
            pkgConfig: path.basename(pkgConfig),
            pkgConfigPath: libplaceboPkgConfigDir,
            defaultLibrary: "static",
            crt: "mt",
            triplet: VCPKG_TRIPLET,
        });

        const buildConfigPath = path.join(this.paths.libplaceboBuildDir, ".nictus-build.json");
        if (
            existsSync(this.paths.libplaceboBuildDir) &&
            (!existsSync(buildConfigPath) ||
                (await readFile(buildConfigPath, "utf8")) !== buildConfig)
        ) {
            await this.filesystem.removeDirectory(
                this.paths.libplaceboBuildDir,
                this.paths.convertThirdPartyDir,
            );
        }

        const mesonArgs = [
            "setup",
            ...(existsSync(path.join(this.paths.libplaceboBuildDir, "build.ninja"))
                ? ["--reconfigure"]
                : []),
            this.paths.libplaceboBuildDir,
            this.paths.libplaceboSourceDir,
            "--backend=ninja",
            "--buildtype=release",
            "--default-library=static",
            "-Db_vscrt=mt",
            "-Dvulkan=disabled",
            "-Dopengl=disabled",
            "-Dd3d11=enabled",
            "-Dglslang=disabled",
            "-Dshaderc=enabled",
            "-Dlcms=disabled",
            "-Ddovi=disabled",
            "-Dlibdovi=disabled",
            "-Ddemos=false",
            "-Dtests=false",
        ];

        this.toolchain.run(meson[0], [...meson.slice(1), ...mesonArgs], {
            env: environment,
        });

        await writeFile(buildConfigPath, buildConfig);
        this.toolchain.run(
            meson[0],
            [...meson.slice(1), "compile", "-C", this.paths.libplaceboBuildDir],
            { env: environment },
        );

        await this.stage(vcpkgInstalled);

        console.log(`libplacebo: ${this.paths.libplaceboInstallDir}`);
    }

    async stage(vcpkgInstalled) {
        await this.filesystem.removeDirectory(
            this.paths.libplaceboInstallDir,
            this.paths.convertThirdPartyDir,
        );

        await mkdir(path.join(this.paths.libplaceboInstallDir, "include"), {
            recursive: true,
        });

        await mkdir(path.join(this.paths.libplaceboInstallDir, "lib"), { recursive: true });

        await cp(
            path.join(this.paths.libplaceboSourceDir, "src", "include", "libplacebo"),
            path.join(this.paths.libplaceboInstallDir, "include", "libplacebo"),
            { recursive: true },
        );

        await copyFile(
            path.join(this.paths.libplaceboBuildDir, "src", "include", "libplacebo", "config.h"),
            path.join(this.paths.libplaceboInstallDir, "include", "libplacebo", "config.h"),
        );

        await copyFile(
            path.join(this.paths.libplaceboSourceDir, "LICENSE"),
            path.join(this.paths.libplaceboInstallDir, "LICENSE"),
        );

        const files = await this.filesystem.listFiles(
            path.join(this.paths.libplaceboBuildDir, "src"),
        );

        const library = files.find((file) =>
            /^libplacebo(?:-\d+)?\.(?:a|lib)$/i.test(path.basename(file)),
        );

        if (!library) {
            throw new Error("libplacebo static library was not produced");
        }

        await copyFile(
            library,
            path.join(
                this.paths.libplaceboInstallDir,
                "lib",
                process.platform === "win32" ? "libplacebo.lib" : "libplacebo.a",
            ),
        );

        for (const file of await this.filesystem.listTopLevelFiles(
            path.join(vcpkgInstalled, "lib"),
        )) {
            if (
                /^(?:shaderc|glslang|MachineIndependent|GenericCodeGen|OGLCompiler|OSDependent|SPIRV|SPVRemapper|spirv-cross).*\.lib$/i.test(
                    path.basename(file),
                )
            ) {
                await copyFile(
                    file,
                    path.join(this.paths.libplaceboInstallDir, "lib", path.basename(file)),
                );
            }
        }

        await writeFile(
            this.paths.libplaceboInstallMarker,
            `${JSON.stringify({
                version: LIBPLACEBO_VERSION,
                linkage: "static",
                crt: "mt",
                triplet: VCPKG_TRIPLET,
            })}\n`,
        );
        if (!(await this.usable())) {
            throw new Error("libplacebo installation is incomplete");
        }
    }

    async ensureVcpkg() {
        if (process.env.VCPKG_ROOT) {
            return process.env.VCPKG_ROOT;
        }

        const globalVcpkg = this.toolchain.findExecutablePath("vcpkg.exe");
        if (globalVcpkg) {
            return path.dirname(globalVcpkg);
        }

        const existing = [
            "C:\\Program Files\\vcpkg",
            "C:\\vcpkg",
            path.join(this.paths.convertThirdPartyDir, "vcpkg"),
        ].find((candidate) => existsSync(path.join(candidate, "vcpkg.exe")));
        if (existing) {
            return existing;
        }

        const destination = path.join(this.paths.convertThirdPartyDir, "vcpkg");
        await mkdir(this.paths.convertThirdPartyDir, { recursive: true });
        this.toolchain.run("git", ["clone", "https://github.com/microsoft/vcpkg.git", destination]);
        this.toolchain.runCmd("bootstrap-vcpkg.bat", ["-disableMetrics"], {
            cwd: destination,
            env: this.toolchain.toolEnvironment([destination]),
        });

        if (!existsSync(path.join(destination, "vcpkg.exe"))) {
            throw new Error("vcpkg bootstrap did not produce vcpkg.exe");
        }

        return destination;
    }

    async usable() {
        const expectedMarker = `${JSON.stringify({
            version: LIBPLACEBO_VERSION,
            linkage: "static",
            crt: "mt",
            triplet: VCPKG_TRIPLET,
        })}\n`;
        const marker = existsSync(this.paths.libplaceboInstallMarker)
            ? await readFile(this.paths.libplaceboInstallMarker, "utf8")
            : undefined;

        return (
            marker === expectedMarker &&
            existsSync(
                path.join(this.paths.libplaceboInstallDir, "include", "libplacebo", "colorspace.h"),
            ) &&
            existsSync(
                path.join(
                    this.paths.libplaceboInstallDir,
                    "lib",
                    process.platform === "win32" ? "libplacebo.lib" : "libplacebo.a",
                ),
            )
        );
    }

    pkgConfigFile(name, prefix, description, version, libraries, includeDirectory) {
        return [
            `prefix=${prefix.replaceAll("\\", "/")}`,
            "exec_prefix=${prefix}",
            "libdir=${prefix}/lib",
            `includedir=${prefix}/${includeDirectory}`,
            "",
            `Name: ${name}`,
            `Description: ${description}`,
            `Version: ${version}`,
            `Libs: -L\${libdir} ${libraries}`,
            "Cflags: -I${includedir}",
            "",
        ].join("\n");
    }
}
