# bead: bead install --frozen against a snapshot the cpanfile has moved away from. It fails
# (exit 1) and names the requirement and the pin, leaves the snapshot alone, lists no
# change, and warns when there's no cpanfile.snapshot.sha256 to check the archives against.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';

my $bead = Bead::Test::bead_bin();

my $app = cli(clean => 1);
my $file = sub { $app->dir->child($_[0]) };
$app->write_cpanfile("requires 'Test::Fatal';\n");
$app->cmd_ok($bead, "install");
$app->cmd_ok($bead, "update", 'Try::Tiny@0.30');
my $snap = $file->('cpanfile.snapshot')->slurp;

subtest 'a pin the cpanfile rules out' => sub {
    $app->write_cpanfile("requires 'Test::Fatal';\nrequires 'Try::Tiny', '0.31';\n");
    $app->cmd($bead, "install", "--frozen");
    is $app->exit_code, 1;
    like $app->stderr, qr/cpanfile\.snapshot pins Try-Tiny-0\.30, and the cpanfile needs Try::Tiny >= 0\.31, so it can't be installed with --frozen\. Run `bead install` without --frozen/;
    is $file->('cpanfile.snapshot')->slurp, $snap, "the snapshot is left alone";
    # a range no release satisfies: installing without --frozen wouldn't help
    $app->write_cpanfile("requires 'Test::Fatal';\nrequires 'Try::Tiny', '>= 99';\n");
    $app->cmd($bead, "install", "--frozen");
    is $app->exit_code, 1;
    like $app->stderr, qr/^error: cpanfile\.snapshot pins Try-Tiny-0\.30, and the cpanfile needs Try::Tiny >= 99, which no release of Try::Tiny satisfies: change the requirement$/m, "says no release satisfies it" or diag $app->stderr;
    unlike $app->stderr, qr/without --frozen/, "and doesn't suggest dropping --frozen";
    # each requirement alone has releases, the two together none: what's checked is both
    # (the runtime and test ones merge into the cpanfile's one requirement)
    $app->write_cpanfile("requires 'Test::Fatal';\nrequires 'Try::Tiny', '> 0.31';\non test => sub {\n    requires 'Try::Tiny', '< 0.32';\n};\n");
    $app->cmd($bead, "install", "--frozen");
    is $app->exit_code, 1;
    like $app->stderr, qr/^error: cpanfile\.snapshot pins Try-Tiny-0\.30, and the cpanfile needs Try::Tiny > 0\.31, < 0\.32, which no release of Try::Tiny satisfies: change the requirement$/m, "the requirements together" or diag $app->stderr;
};

subtest 'a new requirement' => sub {
    $app->write_cpanfile("requires 'Test::Fatal';\nrequires 'Class::Method::Modifiers';\n");
    $app->cmd($bead, "install", "--frozen");
    is $app->exit_code, 1;
    like $app->stderr, qr/Class::Method::Modifiers \(required by the cpanfile\) isn't in cpanfile\.snapshot/;
};

subtest 'a dropped requirement' => sub {
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    $app->cmd_ok($bead, "install", "--frozen");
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
    $app->cmd($bead, "install", "--frozen");
    is $app->exit_code, 1;
    like $app->stderr, qr/Try::Tiny .*\(required by Test-Fatal-[\d.]+\) isn't in cpanfile\.snapshot.*If the snapshot was written on another OS or perl, a dist can need other modules here/;
    $file->('cpanfile.snapshot')->spew($snap);
};

subtest 'no .sha256' => sub {
    $app->write_cpanfile("requires 'Test::Fatal';\n");
    $file->('cpanfile.snapshot.sha256')->remove;
    $app->cmd_ok($bead, "install", "--frozen");
    like $app->stderr, qr/There's no cpanfile\.snapshot\.sha256, so the archives aren't checked/;
    ok !-e $file->('cpanfile.snapshot.sha256'), "--frozen doesn't write it";
};

subtest 'no snapshot' => sub {
    $file->('cpanfile.snapshot')->remove;
    $app->cmd($bead, "install", "--frozen");
    is $app->exit_code, 1;
    like $app->stderr, qr/bead install --frozen installs cpanfile\.snapshot, and there's none here/;
};

done_testing;
