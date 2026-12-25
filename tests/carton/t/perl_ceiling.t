# bead: carton passes over a release that needs a newer perl than the one in use for the
# newest older one that runs (PER-134), where Carton builds the newest and fails. The
# releases are a stand-in CPAN (Bead::Test::Web) whose newest needs perl 5.999, so this
# runs on any perl.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carton';
use Bead::Test::Web;

plan skip_all => "bead only" unless Bead::Test::is_bead();

my $web = Bead::Test::Web->new;
$web->release('Bead-Test-Ceiling', '1.0');
$web->release('Bead-Test-Ceiling', '2.0', perl => '5.999');
local $ENV{BEAD_TEST_WEB} = $web->dir;
local $ENV{PERL_CARTON_MIRROR} = $web->mirror;
(my $version = `perl -e 'printf "%.6f", \$]'`) or plan skip_all => "perl doesn't run";

subtest 'the newest release that runs on this perl' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Bead::Test::Ceiling';\n");
    $app->run_ok("install");
    like $app->stdout, qr/^Skipping Bead-Test-Ceiling-2\.0 for Bead::Test::Ceiling: it needs perl 5\.999, and the perl in use is \Q$version\E; using Bead-Test-Ceiling-1\.0$/m, "says why" or diag $app->stdout, $app->stderr;
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Bead-Test-Ceiling-1\.0$/m, "and pins it";
    $app->run_ok("exec", "perl", "-MBead::Test::Ceiling", "-e", 'print $Bead::Test::Ceiling::VERSION');
    is $app->stdout, "1.0", "exec loads it";

    $app->run_ok("update");
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Bead-Test-Ceiling-1\.0$/m, "update keeps it";
};

subtest 'a range no release of which runs on this perl' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Bead::Test::Ceiling', '2.0';\n");
    $app->run("install");
    isnt $app->exit_code, 0, "fails";
    like $app->stdout . $app->stderr, qr/No release of Bead::Test::Ceiling matching >= 2\.0 runs on perl \Q$version\E, the perl in use: the oldest needs perl 5\.999/, "before building, naming the range and the perl it needs" or diag $app->stderr;
    unlike $app->stdout . $app->stderr, qr/Building Bead-Test-Ceiling-2\.0|Successfully installed Bead-Test-Ceiling/, "nothing in the range is built";
    ok !$app->dir->child('cpanfile.snapshot')->exists, "no snapshot is written";
};

done_testing;
