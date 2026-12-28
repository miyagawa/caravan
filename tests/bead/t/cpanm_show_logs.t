# bead: a failed step prints the end of its log, and where build.log is (cpanminus #552);
# --no-show-logs or BEAD_SHOW_LOGS=0 leaves the tail out, still naming build.log.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'bead';
use Bead::Test::LibDir;

delete local $ENV{BEAD_SHOW_LOGS};
my $app = cli();
$app->path("Dist/Makefile.PL")->spew("die 'bead_show_logs_marker';\n");
my $lib = $app->dir->child("lib");

$app->run_fails("lib", "install", "-L", "lib", "./Dist");
like $app->stderr, qr/See \S+build\.log for details/;
like $app->stderr, qr/^  \| bead_show_logs_marker/m, "the tail by default" or diag $app->stderr;
is_deeply installed($lib), {}, "nothing installed";

$app->run_fails("lib", "install", "--no-show-logs", "-L", "lib", "./Dist");
like $app->stderr, qr/See \S+build\.log for details/;
unlike $app->stderr, qr/bead_show_logs_marker/, "no tail with --no-show-logs";

{
    local $ENV{BEAD_SHOW_LOGS} = 0;
    $app->run_fails("lib", "install", "-L", "lib", "./Dist");
    like $app->stderr, qr/See \S+build\.log for details/;
    unlike $app->stderr, qr/bead_show_logs_marker/, "nor with BEAD_SHOW_LOGS=0";
}
is_deeply installed($lib), {}, "nothing installed";

done_testing;
