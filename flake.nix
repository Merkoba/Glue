{
  description = "glue - a fast, opinionated floating window manager for river, with its own panel";

  inputs.nixpkgs.url = "nixpkgs";
  # Builds the dependencies as a derivation of their own, so that a rebuild
  # of the package only compiles the workspace crates.
  inputs.crane.url = "github:ipetkov/crane";

  outputs = { self, nixpkgs, crane }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" ];
      forAll = f: nixpkgs.lib.genAttrs systems (s: f nixpkgs.legacyPackages.${s});

      buildDeps = pkgs: with pkgs; [
        wayland
        libxkbcommon
        gtk4
        gtk4-layer-shell
        libpulseaudio
        pam
        glib
        pango
        cairo
        gdk-pixbuf
        graphene
      ];

      # One version for the whole workspace, in Cargo.toml.
      version = (nixpkgs.lib.importTOML ./Cargo.toml).workspace.package.version;

      # The Rust side of the package, in two steps: `deps` holds every crate
      # of Cargo.lock compiled and only changes with Cargo.lock or a
      # Cargo.toml; `bins` compiles the workspace on top of it. `tests` does
      # the same for `cargo test`.
      rust = pkgs:
        let
          craneLib = crane.mkLib pkgs;

          common = {
            pname = "glue";
            inherit version;
            # Only what the compiler reads, so that editing anything else
            # (docs, session files) does not compile at all.
            src = pkgs.lib.fileset.toSource {
              root = ./.;
              fileset = pkgs.lib.fileset.unions [
                (craneLib.fileset.commonCargoSources ./.)
                ./protocols
                ./img/wallpaper.jpg
                ./img/glue.jpeg
              ];
            };
            strictDeps = true;
            nativeBuildInputs = [ pkgs.pkg-config ];
            buildInputs = buildDeps pkgs;
            # Tests are `checks` below (`nix flake check`), not a part of
            # every install.
            doCheck = false;
          };

          deps = craneLib.buildDepsOnly (common // {
            # crane runs `cargo check` before `cargo build` by default, a
            # second pass over every dependency that nothing here uses.
            cargoCheckCommand = "true";
          });

          # The dependencies again as `cargo test` wants them: it ignores
          # `panic = "abort"` and builds everything to unwind, so on `deps`
          # it would compile them all over on every run. Only the test
          # build of the check phase runs here.
          testDeps = craneLib.buildDepsOnly (common // {
            doCheck = true;
            cargoCheckCommand = "true";
            cargoBuildCommand = "true";
          });
        in
        {
          bins = craneLib.buildPackage (common // { cargoArtifacts = deps; });
          tests = craneLib.cargoTest (common // { cargoArtifacts = testDeps; doCheck = true; });
        };
    in
    {
      packages = forAll (pkgs: rec {
        # The binaries as cargo leaves them.
        glue-unwrapped = (rust pkgs).bins;

        # The binaries wrapped for GTK, plus the session files. A derivation
        # of its own so that changing those does not compile anything.
        glue = pkgs.stdenv.mkDerivation {
          pname = "glue";
          inherit version;
          src = pkgs.lib.fileset.toSource {
            root = ./.;
            fileset = pkgs.lib.fileset.unions [
              ./session
              ./img/org.glue.Calendar.svg
              ./img/org.glue.Settings.svg
              ./docs/CONFIG.md
              ./README.md
            ];
          };
          nativeBuildInputs = with pkgs; [ wrapGAppsHook4 makeWrapper ];
          buildInputs = buildDeps pkgs;
          dontConfigure = true;
          dontBuild = true;
          installPhase = ''
            runHook preInstall
            install -Dm755 ${glue-unwrapped}/bin/* -t $out/bin
            install -Dm755 session/glue-session $out/bin/glue-session
            install -Dm644 session/glue.desktop $out/share/wayland-sessions/glue.desktop
            substituteInPlace $out/share/wayland-sessions/glue.desktop \
              --replace-fail "Exec=glue-session" "Exec=$out/bin/glue-session"
            install -Dm644 session/glue-portals.conf -t $out/share/xdg-desktop-portal
            install -Dm644 session/glue-session.target -t $out/lib/systemd/user
            install -Dm644 session/org.glue.Calendar.desktop -t $out/share/applications
            install -Dm644 session/org.glue.Settings.desktop -t $out/share/applications
            install -Dm644 img/org.glue.Calendar.svg img/org.glue.Settings.svg \
              -t $out/share/icons/hicolor/scalable/apps
            install -Dm644 docs/CONFIG.md README.md -t $out/share/doc/glue
            runHook postInstall
          '';
          # The session script needs river; everything else it starts is
          # looked up in the user's PATH.
          postFixup = ''
            wrapProgram $out/bin/glue-session --prefix PATH : ${pkgs.lib.makeBinPath [ pkgs.river ]}
          '';
          passthru.providedSessions = [ "glue" ];
          meta = {
            description = "Floating window manager for river with manual snapping, plus a dark panel";
            license = pkgs.lib.licenses.gpl3Only;
            platforms = pkgs.lib.platforms.linux;
          };
        };
        default = glue;
      });

      # `programs.glue.enable` for a NixOS configuration.
      nixosModules.default = import ./nix/module.nix self;

      # `cargo test` of the workspace, on a dependency build of its own.
      checks = forAll (pkgs: { tests = (rust pkgs).tests; });

      devShells = forAll (pkgs: {
        default = pkgs.mkShell {
          nativeBuildInputs = with pkgs; [
            rustc
            cargo
            clippy
            rustfmt
            rust-analyzer
            pkg-config
            mold
          ];
          buildInputs = buildDeps pkgs;
          packages = with pkgs; [ river grim wlr-randr foot ];
          RUST_SRC_PATH = "${pkgs.rustPlatform.rustLibSrc}";
          # Link with mold in the dev shell only; linking the GTK panel is a
          # large share of each incremental rebuild.
          RUSTFLAGS = "-C link-arg=-fuse-ld=mold";
          # The binaries cargo builds are not wrapped like the package's, so
          # GTK has to be told here where the settings schemas of its own
          # dialogs are (color and file chooser in glue-settings); a dialog
          # whose schema is missing ends the program.
          shellHook = ''
            export XDG_DATA_DIRS="${pkgs.gtk4}/share/gsettings-schemas/${pkgs.gtk4.name}''${XDG_DATA_DIRS:+:$XDG_DATA_DIRS}"
          '';
        };
      });
    };
}
