# bead: bead install passes over a release that needs a newer perl than the cpanfile's
# requires 'perl' for the newest older one that runs (PER-134); with no requires 'perl' it
# builds the newest, fails, and says which line picks one that runs. The releases are a
# stand-in CPAN (Bead::Test::Web) whose newest needs perl 5.999, so this runs on any perl.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'bead';
use Bead::Test::Web;

my $web = Bead::Test::Web->new;
$web->release('Bead-Test-Ceiling', '1.0');
$web->release('Bead-Test-Ceiling', '2.0', perl => '5.999');
local $ENV{BEAD_TEST_WEB} = $web->dir;
my $mirror = $web->mirror;
(my $version = `perl -e 'printf "%vd", \$^V'`) or plan skip_all => "perl doesn't run";

subtest "bead install: the newest release that runs on the cpanfile's perl" => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$mirror';\nrequires 'perl', '5.008001';\nrequires 'Bead::Test::Ceiling';\n");
    $app->run("install");
    is $app->exit_code, 0 or diag $app->stderr;
    like $app->stderr, qr/^Skipping Bead-Test-Ceiling-2\.0 for Bead::Test::Ceiling: it needs perl 5\.999, and the cpanfile's requires 'perl' allows 5\.008001; using Bead-Test-Ceiling-1\.0$/m, "says why" or diag $app->stdout, $app->stderr;
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Bead-Test-Ceiling-1\.0$/m, "and pins it";
    $app->run("exec", "perl", "-MBead::Test::Ceiling", "-e", 'print $Bead::Test::Ceiling::VERSION');
    is $app->stdout, "1.0", "exec loads it" or diag $app->stderr;
    ok glob($app->dir->child(".state/bead-home/builds/*/*/Bead-Test-Ceiling-1.0*")->stringify), "1.0 is built";
    ok !glob($app->dir->child(".state/bead-home/builds/*/*/Bead-Test-Ceiling-2.0*")->stringify), "2.0 isn't";
    # the build logs: 1.0's build is in its own, not in the passed-over 2.0's
    my $run = $app->run_dir;
    like $run->child("Bead-Test-Ceiling-1.0.log")->slurp, qr/^Building Bead-Test-Ceiling-1\.0$/m, "1.0's build log has its build";
    my $rejected = $run->child("Bead-Test-Ceiling-2.0.log");
    unlike $rejected->exists ? $rejected->slurp : '', qr/Ceiling-1\.0/, "2.0's has nothing of 1.0's";
    $app->run("update");
    is $app->exit_code, 0 or diag $app->stderr;
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Bead-Test-Ceiling-1\.0$/m, "update keeps it";
};

subtest "bead install: a range no release of which runs on the cpanfile's perl" => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$mirror';\nrequires 'perl', '5.008001';\nrequires 'Bead::Test::Ceiling', '2.0';\n");
    $app->run("install", "-v");
    isnt $app->exit_code, 0, "fails";
    unlike $app->stderr, qr/^(?:Fetching|Configuring|Building) .*Bead-Test-Ceiling-2\.0/m, "without fetching or starting to build 2.0";
    like $app->stderr, qr/^error: no release of Bead::Test::Ceiling satisfies >= 2\.0 and runs on perl 5\.008001, the cpanfile's requires 'perl'; the oldest needs perl 5\.999$/m, "naming the range and the perl it needs" or diag $app->stderr;
    ok !glob($app->dir->child(".state/bead-home/builds/*/*/Bead-Test-Ceiling-2.0*")->stringify), "nothing in the range is built";
    ok !$app->dir->child('cpanfile.snapshot')->exists, "no snapshot is written";
};

subtest "bead install with no requires 'perl': the newest needs a newer perl" => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$mirror';\nrequires 'Bead::Test::Ceiling';\n");
    $app->run("install", "-v");
    isnt $app->exit_code, 0, "fails: nothing says which perl to pick releases for";
    like $app->stderr, qr/^(?:Fetching|Configuring|Building) .*Bead-Test-Ceiling-2\.0/m, "after trying 2.0";
    like $app->stderr, qr/^error: Bead-Test-Ceiling-2\.0 \(for Bead::Test::Ceiling\) needs perl 5\.999, and the perl in use is \Q$version\E\. To pick releases that run on it \(Bead-Test-Ceiling-1\.0 does\), add requires 'perl', '\Q$]\E' to the cpanfile$/m, "says why, and the line that fixes it" or diag $app->stderr;
    ok !$app->dir->child('cpanfile.snapshot')->exists, "no snapshot is written";

    # the line it gives
    $app->write_cpanfile("mirror '$mirror';\nrequires 'perl', '$]';\nrequires 'Bead::Test::Ceiling';\n");
    $app->run("install");
    is $app->exit_code, 0, "with it, the install picks 1.0" or diag $app->stderr;
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Bead-Test-Ceiling-1\.0$/m, "and pins it";
};

done_testing;
