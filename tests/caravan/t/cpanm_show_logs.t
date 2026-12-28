# caravan: a failed step prints the end of its log, and where the dist's own build log is
# (cpanminus #552); --no-show-logs or CARAVAN_SHOW_LOGS=0 leaves the tail out, still naming
# the log.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

delete local $ENV{CARAVAN_SHOW_LOGS};
my $app = cli();
$app->path("Dist/Makefile.PL")->spew("die 'caravan_show_logs_marker';\n");
my $lib = $app->dir->child("lib");

$app->run_fails("lib", "install", "-L", "lib", "./Dist");
# (a path may have spaces in it, and \ on Windows)
like $app->stderr, qr{See .+[/\\]Dist\.log for details}, "the dist's own log";
like $app->stderr, qr/^  \| caravan_show_logs_marker/m, "the tail by default" or diag $app->stderr;
like $app->stderr, qr{^  \| caravan_show_logs_marker.*\n(?:  \|.*\n)*  build log: .+[/\\]Dist\.log$}m, "then the log it's from";
my($log) = $app->stderr =~ m{See (.+[/\\]Dist\.log) for details};
like Path::Tiny::path($log)->slurp, qr/caravan_show_logs_marker/, "which has the dist's output";
unlike Path::Tiny::path($log)->parent->child("build.log")->slurp, qr/caravan_show_logs_marker/, "and the run's build.log doesn't";
is_deeply installed($lib), {}, "nothing installed";

$app->run_fails("lib", "install", "--no-show-logs", "-L", "lib", "./Dist");
like $app->stderr, qr{See .+[/\\]Dist\.log for details};
unlike $app->stderr, qr/caravan_show_logs_marker/, "no tail with --no-show-logs";

{
    local $ENV{CARAVAN_SHOW_LOGS} = 0;
    $app->run_fails("lib", "install", "-L", "lib", "./Dist");
    like $app->stderr, qr{See .+[/\\]Dist\.log for details};
    unlike $app->stderr, qr/caravan_show_logs_marker/, "nor with CARAVAN_SHOW_LOGS=0";
}
is_deeply installed($lib), {}, "nothing installed";

done_testing;
