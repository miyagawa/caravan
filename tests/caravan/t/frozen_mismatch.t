# caravan: caravan install --frozen against a snapshot the cpanfile has moved away from. It fails
# (exit 1) and names the requirement and the pin, leaves the snapshot alone, lists no
# change, and warns when there's no cpanfile.snapshot.sha256 to check the archives against.
use strict;
use Test::More;
use version;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';


my $app = cli(clean => 1);
my $file = sub { $app->dir->child($_[0]) };
$app->write_cpanfile("requires 'Test::Fatal';\n");
$app->run_ok("install");
$app->run_ok("update", 'Try::Tiny@0.30');
my $snap = $file->('cpanfile.snapshot')->slurp;

subtest 'a pin the cpanfile rules out' => sub {
    $app->write_cpanfile("requires 'Test::Fatal';\nrequires 'Try::Tiny', '0.31';\n");
    $app->run("install", "--frozen");
    is $app->exit_code, 1;
    like $app->stderr, qr/cpanfile\.snapshot pins Try-Tiny-0\.30, and the cpanfile needs Try::Tiny >= 0\.31, so it can't be installed with --frozen\. Run `caravan install` without --frozen/;
    is $file->('cpanfile.snapshot')->slurp, $snap, "the snapshot is left alone";
    # a range no release satisfies: installing without --frozen wouldn't help
    $app->write_cpanfile("requires 'Test::Fatal';\nrequires 'Try::Tiny', '>= 99';\n");
    $app->run("install", "--frozen");
    is $app->exit_code, 1;
    like $app->stderr, qr/^error: cpanfile\.snapshot pins Try-Tiny-0\.30, and the cpanfile needs Try::Tiny >= 99, which no release of Try::Tiny satisfies: change the requirement$/m, "says no release satisfies it" or diag $app->stderr;
    unlike $app->stderr, qr/without --frozen/, "and doesn't suggest dropping --frozen";
    # each requirement alone has releases, the two together none: what's checked is both
    # (the runtime and test ones merge into the cpanfile's one requirement)
    $app->write_cpanfile("requires 'Test::Fatal';\nrequires 'Try::Tiny', '> 0.31';\non test => sub {\n    requires 'Try::Tiny', '< 0.32';\n};\n");
    $app->run("install", "--frozen");
    is $app->exit_code, 1;
    like $app->stderr, qr/^error: cpanfile\.snapshot pins Try-Tiny-0\.30, and the cpanfile needs Try::Tiny > 0\.31, < 0\.32, which no release of Try::Tiny satisfies: change the requirement$/m, "the requirements together" or diag $app->stderr;
};

subtest 'a new requirement' => sub {
    $app->write_cpanfile("requires 'Test::Fatal';\nrequires 'Class::Method::Modifiers';\n");
    $app->run("install", "--frozen");
    is $app->exit_code, 1;
    like $app->stderr, qr/Class::Method::Modifiers \(required by the cpanfile\) isn't in cpanfile\.snapshot/;
};

subtest 'a dropped requirement' => sub {
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    $app->run_ok("install", "--frozen");
    unlike $app->stdout, qr/^ - Test-Fatal/m, "no change listed: the snapshot keeps it";
    is $file->('cpanfile.snapshot')->slurp, $snap;
};

# PER-47: a dist needs a module the snapshot lacks, as when it was written on another OS or
# perl (a dynamic_config dist): the error says so
subtest 'a dist needs a module the snapshot lacks' => sub {
    $app->write_cpanfile("requires 'Test::Fatal';\n");
    (my $without = $snap) =~ s/^  Try-Tiny-.*?\n(?=  \S|\z)//ms;
    isnt $without, $snap, "Try-Tiny taken out";
    $file->('cpanfile.snapshot')->spew($without);
    $app->run("install", "--frozen");
    is $app->exit_code, 1;
    like $app->stderr, qr/Try::Tiny .*\(required by Test-Fatal-[\d.]+\) isn't in cpanfile\.snapshot.*If the snapshot was written on another OS or perl, a dist can need other modules here/;
    $file->('cpanfile.snapshot')->spew($snap);
};

subtest 'no .sha256' => sub {
    $app->write_cpanfile("requires 'Test::Fatal';\n");
    $file->('cpanfile.snapshot.sha256')->remove;
    $app->run_ok("install", "--frozen");
    like $app->stderr, qr/There's no cpanfile\.snapshot\.sha256, so the archives aren't checked/;
    ok !-e $file->('cpanfile.snapshot.sha256'), "--frozen doesn't write it";
};

subtest 'no snapshot' => sub {
    $file->('cpanfile.snapshot')->remove;
    $app->run("install", "--frozen");
    is $app->exit_code, 1;
    like $app->stderr, qr/caravan install --frozen installs cpanfile\.snapshot, and there's none here/;
};

# Carton's `carton check` (xt/cli/check.t) is `caravan install --frozen`: it passes while the
# snapshot satisfies the cpanfile, fails naming the pin when it doesn't, and a requirement no
# release meets fails a plain install too, leaving the snapshot as it was
subtest 'carton check, as install --frozen' => sub {
    my $c = cli();
    my $snapshot = sub { $c->dir->child('cpanfile.snapshot')->slurp };
    my $loaded = sub {
        $c->run_ok("exec", "perl", "-MTry::Tiny", "-e", 'print $Try::Tiny::VERSION');
        $c->stdout;
    };
    $c->write_cpanfile("requires 'Try::Tiny', '== 0.11';\n");
    $c->run_ok("install");
    $c->run_ok("install", "--frozen");
    $c->run_ok("list");
    like $c->stdout, qr/^Try::Tiny \(0\.11\)$/m, "list: Try::Tiny 0.11";
    like $snapshot->(), qr/^  Try-Tiny-0\.11$/m, "the snapshot pins it";
    is $loaded->(), "0.11", "exec loads it";

    $c->write_cpanfile("requires 'Try::Tiny', '0.16';\n");
    $c->run("install", "--frozen");
    is $c->exit_code, 1, "a newer minimum: --frozen fails";
    like $c->stderr, qr/cpanfile\.snapshot pins Try-Tiny-0\.11, and the cpanfile needs Try::Tiny >= 0\.16, so it can't be installed with --frozen/;
    like $snapshot->(), qr/^  Try-Tiny-0\.11$/m, "... leaving the pin";
    # (a TODO in Carton: its exec doesn't check the lock)
    $c->run("exec", "perl", "-e1");
    like $c->stderr, qr/cpanfile has changed since the last `caravan install`/, "exec says the cpanfile changed" or diag $c->stderr;

    $c->run_ok("install");
    my ($new) = $snapshot->() =~ /^  Try-Tiny-(\S+)$/m;
    ok $new && version->parse($new) >= version->parse("0.16"), "install moves the pin to >= 0.16 ($new)";
    $c->run_ok("install", "--frozen");
    $c->run_ok("list");
    like $c->stdout, qr/^Try::Tiny \(\Q$new\E\)$/m, "list: the new version";
    is $loaded->(), $new, "exec loads it";

    $c->write_cpanfile("requires 'Try::Tiny', '10.00';\n");
    my $before = $snapshot->();
    $c->run("install", "--frozen");
    is $c->exit_code, 1, "no release meets it: --frozen fails";
    like $c->stderr, qr/^error: cpanfile\.snapshot pins Try-Tiny-\Q$new\E, and the cpanfile needs Try::Tiny >= 10\.00, which no release of Try::Tiny satisfies/m or diag $c->stderr;
    $c->run("install");
    is $c->exit_code, 1, "... and so does a plain install";
    like $c->stderr, qr/^error: no release of Try::Tiny satisfies >= 10\.00 \(the latest is \Q$new\E\)$/m, "... naming the module" or diag $c->stderr;
    is $snapshot->(), $before, "... leaving the snapshot";
    $c->run("install", "--frozen");
    is $c->exit_code, 1, "still unsatisfied after the failed install";

    # a downgrade: the pinned version is newer than the cpanfile's exact one
    $c->write_cpanfile("requires 'Try::Tiny', '== 0.11';\n");
    $c->run("install", "--frozen");
    is $c->exit_code, 1, "an exact older version: --frozen fails";
    like $c->stderr, qr/cpanfile\.snapshot pins Try-Tiny-\Q$new\E, and the cpanfile needs Try::Tiny == 0\.11, so it can't be installed with --frozen/ or diag $c->stderr;

    # an unused module (a TODO in Carton, which can't detect it): a plain install drops it
    $c->write_cpanfile("");
    $c->run_ok("install");
    $c->run_ok("list");
    is $c->stdout, "", "nothing is listed once the cpanfile needs nothing";
    unlike $snapshot->(), qr/Try-Tiny/, "and the snapshot drops it";
};

done_testing;
