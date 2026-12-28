# bead: carmel passes over a release that needs a newer perl than the one in use for the
# newest older one that runs (PER-134), where Carmel builds the newest and fails. The
# releases are a stand-in CPAN (Bead::Test::Web) whose newest needs perl 5.999, so this
# runs on any perl. The main CLI passes over it too, with the cpanfile's requires 'perl' as
# the ceiling.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';
use Bead::Test::Web;

my $web = Bead::Test::Web->new;
$web->release('Bead-Test-Ceiling', '1.0');
$web->release('Bead-Test-Ceiling', '2.0', perl => '5.999');
local $ENV{BEAD_TEST_WEB} = $web->dir;
my $mirror = $web->mirror;
(my $version = `perl -e 'printf "%vd", \$^V'`) or plan skip_all => "perl doesn't run";

subtest 'the newest release that runs on this perl' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$mirror';\nrequires 'Bead::Test::Ceiling';\n");
    $app->run_ok("install");
    like $app->stdout, qr/^Skipping Bead-Test-Ceiling-2\.0 for Bead::Test::Ceiling: it needs perl 5\.999, and the perl in use is \Q$version\E; using Bead-Test-Ceiling-1\.0$/m, "says why" or diag $app->stdout, $app->stderr;
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Bead-Test-Ceiling-1\.0$/m, "and pins it";

    $app->run_ok("update");
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Bead-Test-Ceiling-1\.0$/m, "update keeps it";
};

subtest 'a range no release of which runs on this perl' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$mirror';\nrequires 'Bead::Test::Ceiling', '2.0';\n");
    $app->run("install");
    isnt $app->exit_code, 0, "fails";
    like $app->stdout . $app->stderr, qr/No release of Bead::Test::Ceiling matching >= 2\.0 runs on perl \Q$version\E, the perl in use: the oldest needs perl 5\.999/, "before building, naming the range and the perl it needs" or diag $app->stderr;
    unlike $app->stdout . $app->stderr, qr/Building Bead-Test-Ceiling-2\.0|Successfully installed Bead-Test-Ceiling/, "nothing in the range is built";
    ok !$app->dir->child('cpanfile.snapshot')->exists, "no snapshot is written";
};

# the main CLI (from Carton's carton perl_ceiling test). Its ceiling is the cpanfile's
# requires 'perl', not the perl in use: with none, it picks 2.0 and fails building it
# (core_modules.t has the same with CPAN's HTML::Tagset)
my $bead = Bead::Test::bead_bin();
subtest "bead install: the newest release that runs on the cpanfile's perl" => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$mirror';\nrequires 'perl', '5.008001';\nrequires 'Bead::Test::Ceiling';\n");
    $app->cmd($bead, "install");
    is $app->exit_code, 0 or diag $app->stderr;
    like $app->stderr, qr/^Skipping Bead-Test-Ceiling-2\.0 for Bead::Test::Ceiling: it needs perl 5\.999, and the cpanfile's requires 'perl' allows 5\.008001; using Bead-Test-Ceiling-1\.0$/m, "says why" or diag $app->stdout, $app->stderr;
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Bead-Test-Ceiling-1\.0$/m, "and pins it";
    $app->cmd($bead, "exec", "perl", "-MBead::Test::Ceiling", "-e", 'print $Bead::Test::Ceiling::VERSION');
    is $app->stdout, "1.0", "exec loads it" or diag $app->stderr;
    ok glob($app->dir->child(".state/bead-home/builds/*/*/Bead-Test-Ceiling-1.0*")->stringify), "1.0 is built";
    ok !glob($app->dir->child(".state/bead-home/builds/*/*/Bead-Test-Ceiling-2.0*")->stringify), "2.0 isn't";
    $app->cmd($bead, "update");
    is $app->exit_code, 0 or diag $app->stderr;
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Bead-Test-Ceiling-1\.0$/m, "update keeps it";
};

subtest "bead install: a range no release of which runs on the cpanfile's perl" => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$mirror';\nrequires 'perl', '5.008001';\nrequires 'Bead::Test::Ceiling', '2.0';\n");
    $app->cmd($bead, "install", "-v");
    isnt $app->exit_code, 0, "fails";
    unlike $app->stderr, qr/^(?:Fetching|Configuring|Building) .*Bead-Test-Ceiling-2\.0/m, "without fetching or starting to build 2.0";
    like $app->stderr, qr/^error: no release of Bead::Test::Ceiling satisfies >= 2\.0 and runs on perl 5\.008001, the cpanfile's requires 'perl'; the oldest needs perl 5\.999$/m, "naming the range and the perl it needs" or diag $app->stderr;
    ok !glob($app->dir->child(".state/bead-home/builds/*/*/Bead-Test-Ceiling-2.0*")->stringify), "nothing in the range is built";
    ok !$app->dir->child('cpanfile.snapshot')->exists, "no snapshot is written";
};

subtest "bead install with no requires 'perl': the newest needs a newer perl" => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$mirror';\nrequires 'Bead::Test::Ceiling';\n");
    $app->cmd($bead, "install", "-v");
    isnt $app->exit_code, 0, "fails: nothing says which perl to pick releases for";
    like $app->stderr, qr/^(?:Fetching|Configuring|Building) .*Bead-Test-Ceiling-2\.0/m, "after trying 2.0";
    like $app->stderr, qr/^error: Bead-Test-Ceiling-2\.0 \(for Bead::Test::Ceiling\) needs perl 5\.999, and the perl in use is \Q$version\E\. To pick releases that run on it \(Bead-Test-Ceiling-1\.0 does\), add requires 'perl', '\Q$]\E' to the cpanfile$/m, "says why, and the line that fixes it" or diag $app->stderr;
    ok !$app->dir->child('cpanfile.snapshot')->exists, "no snapshot is written";

    # the line it gives
    $app->write_cpanfile("mirror '$mirror';\nrequires 'perl', '$]';\nrequires 'Bead::Test::Ceiling';\n");
    $app->cmd($bead, "install");
    is $app->exit_code, 0, "with it, the install picks 1.0" or diag $app->stderr;
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Bead-Test-Ceiling-1\.0$/m, "and pins it";
};

done_testing;
