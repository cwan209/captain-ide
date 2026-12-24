use super::*;

/// A repository in a folder that is no temporary one: those are open to every command.
fn repo(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/shell-own")
        .join(format!("{name}-{}", std::process::id()));
    for d in [
        "own/.git",
        "own/sub/scripts",
        "own/node_modules/.bin",
        "other/.git",
    ] {
        std::fs::create_dir_all(dir.join(d)).unwrap();
    }
    for f in [
        "own/run.sh",
        "own/node_modules/.bin/vitest",
        "own/sub/scripts/test.sh",
        "other/run.sh",
        "other/server.key",
    ] {
        std::fs::write(dir.join(f), "").unwrap();
    }
    let _ = std::os::unix::fs::symlink(dir.join("other"), dir.join("own/link"));
    dir.canonicalize().unwrap()
}

fn own_or_looks(line: &str, cwd: &Path, folder: &Path) -> bool {
    only_own(line, cwd, folder, &folder.with_file_name("captain"))
}

#[test]
fn the_repositorys_own_commands_need_no_card() {
    let dir = repo("own");
    let own = dir.join("own");
    let at = own.display();
    let lines = [
        "make test > $TMPDIR/test.log 2>&1; echo \"exit $?\"; tail -8 $TMPDIR/test.log",
        "make test 2>&1 | tail -40",
        "make -C sub -j8 test-unit V=1 > \"${TMPDIR}/a b.log\" 2>&1 && grep -n FAIL \"$TMPDIR/a b.log\"",
        "npm run test:unit -- --grep 'a|b'",
        "pnpm install && pnpm test",
        "CGO_ENABLED=0 go test ./... -run 'TestA|TestB' -count=1 | grep -v ok",
        "go test -race -count=1 ./a ./b/... 2>&1 | grep -E \"^(ok|FAIL|---)\"",
        "go test ./... 2>&1 | tee $TMPDIR/t.log | grep -A 5 -- '--- FAIL' | sed -n '1,80p'",
        "GOOGLE_APPLICATION_CREDENTIALS=$HOME/.config/gcloud/x.json go test ./...",
        "export KUBECONFIG=$HOME/.kube/config; make e2e",
        "npx vitest run",
        "docker info",
        "sed -n 15,45p \"$TMPDIR/bbtest.log\"; grep -n \"bbtest\" run.sh | head",
        "sed -n '/BEGIN/,/END/p' run.sh",
        "tail -50 $TMPDIR/a.log",
        "cat /etc/hosts",
        "npm exec -- vitest run",
        "DOCKER_HOST=unix://$HOME/.colima/default/docker.sock make test",
        "cargo test -p x 2>&1 | tail -5",
        "./run.sh --fast",
        "bash sub/scripts/test.sh",
        "timeout 600 uv run pytest -k x > /tmp/x.log 2>&1",
        "docker compose up -d --wait && make test",
        "docker build -t app:dev .",
        "git status --short && make build",
        "git commit -m 'feat: a'",
    ];
    for line in lines {
        assert!(own_or_looks(line, &own, &own), "{line}");
    }
    let sub = format!("cd {at}/sub && ./scripts/test.sh");
    assert!(own_or_looks(&sub, &own, &own), "{sub}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn what_says_that_it_reaches_further_still_asks() {
    let dir = repo("other");
    let own = dir.join("own");
    let other = dir.join("other");
    let at = other.display();
    let lines = [
        "gcloud auth print-access-token",
        "make test && gcloud projects list",
        "cat ~/.config/gcloud/application_default_credentials.json",
        "npx some-package",
        "cat /etc/shadow",
        "grep -r key /etc",
        "sed -n 'w /etc/x' run.sh",
        "sed -i s/a/b/ run.sh",
        "cat link/server.key",
        "make test | tee ~/.zshrc",
        "docker run --rm alpine ls",
        "docker compose down -v",
        "docker compose run -v ~/.ssh:/x web",
        "docker compose run -v $HOME/.ssh:/x web",
        "docker build -f /etc/x .",
        "docker build --secret id=k,src=$HOME/.ssh/id_ed25519 .",
        "make deploy",
        "make install",
        "make test-and-publish",
        "npm publish",
        "npm install -g x",
        "npm run release:prod",
        "go run example.com/x@latest",
        "go install ./...",
        "make --eval='x:;id' x",
        "make -C .. test",
        "make -C link test",
        "make -f/etc/x",
        "make test > ~/.zshrc",
        "make test > $HOME/.zshrc",
        "make test > ../x.log",
        "make test > $TMPDIR/../x.log",
        "make test && rm -rf sub",
        "make test && cat ~/.ssh/id_ed25519",
        "make test & rm -rf sub",
        "make test; $(rm -rf sub)",
        "make test < /etc/passwd",
        "PATH=/x make test",
        "bash -c 'rm -rf x'",
        "bash $TMPDIR/x.sh",
        "bash link/run.sh",
        "./missing.sh",
        "python3 -c 'print(1)'",
        "git commit --no-verify -m a",
        "git push",
        "git status && git push",
    ];
    for line in lines {
        assert!(!own_or_looks(line, &own, &own), "{line}");
    }
    for line in [
        format!("cd {at} && make test"),
        format!("cd {at} && git commit -m a"),
        format!("{at}/run.sh"),
    ] {
        assert!(!own_or_looks(&line, &own, &own), "{line}");
    }
    assert!(!own_or_looks("make test", &other, &own));
    assert!(!own_or_looks(
        "make test",
        &own.join("sub"),
        &own.join("sub")
    ));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_yes_covers_the_same_command_with_another_log_or_tail() {
    let dir = repo("kind");
    let own = dir.join("own");
    let kind = |l: &str| kind_of(l, &own);
    let first = kind("make deploy > $TMPDIR/a.log 2>&1; tail -8 $TMPDIR/a.log");
    assert!(first.is_some());
    assert_eq!(first, kind("make deploy 2>&1 | tail -40"));
    assert_ne!(first, kind("make deploy && rm -rf sub"));
    assert_ne!(first, kind("cd sub && make deploy"));
    for (one, other) in [
        ("echo 'select 1' | psql db", "echo 'drop table a' | psql db"),
        ("cat a.sql | psql db", "cat b.sql | psql db"),
        ("echo a | sort | xargs rm", "echo b | sort | xargs rm"),
        (
            "kubectl delete ns a",
            "export KUBECONFIG=/etc/prod.yaml; kubectl delete ns a",
        ),
        (
            "export STAGE=test; make deploy",
            "export STAGE=live; make deploy",
        ),
    ] {
        assert!(kind(one).is_some(), "{one}");
        assert_ne!(kind(one), kind(other), "{other}");
    }
    assert_eq!(
        kind("echo 'select 1' | psql db | head -3"),
        kind("git status; echo 'select 1' | psql db 2>&1 | tail -5")
    );

    let run = kind("docker run --rm alpine:3 ls");
    assert!(run.is_some());
    assert_eq!(
        run,
        kind("docker run -d -v ./data:/data postgres | head -1")
    );
    for opens in [
        "docker run -v ~/.ssh:/x alpine ls",
        "docker run -v/:/x alpine ls",
        "docker run --mount type=bind,src=/etc,dst=/x alpine",
        "docker run --privileged alpine",
        "docker run --pid=host alpine",
        "docker rm web",
    ] {
        assert_ne!(run, kind(opens), "{opens}");
    }
    assert_ne!(kind("docker rm a"), kind("docker rm b"));
    assert_eq!(kind("make deploy > ~/.zshrc"), None);
    std::fs::remove_dir_all(&dir).unwrap();
}
