# bead: carton passes over a release that needs a newer perl than the one in use for the
# newest older one that runs (PER-134), where Carton builds the newest and fails
use strict;
use File::Basename ();
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carton';

plan skip_all => "bead only" unless Bead::Test::is_bead();
my $perl = Bead::Test::old_perl() or plan skip_all => "needs a perl older than 5.010001 (BEAD_TEST_OLD_PERL)";
local $ENV{PATH} = File::Basename::dirname($perl) . ":$ENV{PATH}";
(my $version = `$perl -e 'printf "%.6f", \$]'`) or plan skip_all => "$perl doesn't run";

subtest 'the newest release that runs on this perl' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'HTML::Tagset';\n");
    $app->run_ok("install");
    like $app->stdout, qr/^Skipping HTML-Tagset-3\.24 for HTML::Tagset: it needs perl 5\.010001, and the perl in use is \Q$version\E; using HTML-Tagset-3\.20$/m, "says why" or diag $app->stdout;
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  HTML-Tagset-3\.20$/m, "and pins it";
    $app->run_ok("exec", "perl", "-MHTML::Tagset", "-e", 'print $HTML::Tagset::VERSION');
    is $app->stdout, "3.20", "exec loads it";

    $app->run_ok("update");
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  HTML-Tagset-3\.20$/m, "update keeps it";
};

subtest 'a range no release of which runs on this perl' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'HTML::Tagset', '3.22';\n");
    $app->run("install");
    isnt $app->exit_code, 0, "fails";
    like $app->stdout . $app->stderr, qr/No release of HTML::Tagset matching >= 3\.22 runs on perl \Q$version\E, the perl in use: the oldest needs perl 5\.010001/, "before building, naming the range and the perl it needs" or diag $app->stderr;
    unlike $app->stdout . $app->stderr, qr/Building HTML-Tagset-3\.2[24]|Successfully installed HTML-Tagset/, "nothing in the range is built";
    ok !$app->dir->child('cpanfile.snapshot')->exists, "no snapshot is written";
};

done_testing;
