//! Local, dependency-free builds shared by offline and opt-in desktop tests.
use super::ownership::Status;
use std::{fs, path::Path, process::Command};

#[derive(Clone, Copy)]
pub struct Case {
    pub cmd: &'static str,
    pub file: &'static str,
    pub status: Status,
}
pub const CASES:[Case;4]=[
    Case{cmd:"esbuild.exe sample.js --bundle --outfile=build/bundle.js --metafile=build/meta.json",file:"build/bundle.js",status:Status::Esbuild},
    Case{cmd:"tsc.cmd sample.ts --skipLibCheck --outDir build --pretty false --listEmittedFiles",file:"build/sample.js",status:Status::TypeScript},
    Case{cmd:"dotnet build Sample.csproj --no-restore --disable-build-servers -o build -v:q -getTargetResult:Build",file:"build/Sample.dll",status:Status::MsBuild},
    Case{cmd:"cmake --build build",file:"build/result.bin",status:Status::CMake},
];

pub fn invoke(root: &Path, cmd: &str) -> String {
    // All commands are test constants. Never run provider text.
    let mut words = cmd.split_ascii_whitespace();
    let result = Command::new(words.next().unwrap())
        .args(words)
        .current_dir(root)
        .output()
        .unwrap_or_else(|e| panic!("{cmd}: {e}"));
    assert!(result.status.success(), "{cmd} {result:?}");
    format!(
        "{}{}",
        String::from_utf8(result.stdout).unwrap(),
        String::from_utf8(result.stderr).unwrap()
    )
}

pub fn web_inputs(root: &Path) {
    fs::write(root.join("sample.js"), "console.log('fixture');").unwrap();
    fs::write(root.join("sample.ts"), "export const count: number = 7;").unwrap();
}

impl Case {
    pub fn prepare(self, root: &Path) {
        match self.status {
            Status::Esbuild | Status::TypeScript => web_inputs(root),
            Status::MsBuild => {
                let version = invoke(root, "dotnet --version");
                let major = version
                    .trim()
                    .split('.')
                    .next()
                    .unwrap()
                    .parse::<u32>()
                    .unwrap();
                assert!(major >= 8);
                fs::write(root.join("Sample.csproj"),format!(r#"<Project Sdk="Microsoft.NET.Sdk"><PropertyGroup><TargetFramework>net{major}.0</TargetFramework><NuGetAudit>false</NuGetAudit><DebugType>none</DebugType></PropertyGroup></Project>"#)).unwrap();
                fs::write(
                    root.join("Sample.cs"),
                    "public class Sample { public int Count => 7; }",
                )
                .unwrap();
                fs::write(
                    root.join("NuGet.Config"),
                    "<configuration><packageSources><clear /></packageSources></configuration>",
                )
                .unwrap();
                invoke(root,"dotnet restore Sample.csproj --configfile NuGet.Config --disable-build-servers");
            }
            Status::CMake => {
                fs::write(root.join("data.txt"), "fruit").unwrap();
                fs::write(root.join("CMakeLists.txt"),r#"cmake_minimum_required(VERSION 3.20)
project(Fixture NONE)
add_custom_command(OUTPUT result.bin COMMAND "${CMAKE_COMMAND}" -E tar cf "${CMAKE_BINARY_DIR}/result.bin" --format=gnutar data.txt WORKING_DIRECTORY "${CMAKE_SOURCE_DIR}" DEPENDS data.txt VERBATIM)
add_custom_target(generate ALL DEPENDS result.bin)
"#).unwrap();
                invoke(root, "cmake -S . -B build -G Ninja");
            }
            _ => unreachable!(),
        }
    }
}
