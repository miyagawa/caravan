# caravan: a cpanfile's `dist =>` names a CPAN release by PAUSE path, with `mirror =>` the
# mirror to fetch it from, and `url =>` an archive URL. From cpanminus's
# xt/cpanfile_dist.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;
use Caravan::Test::Snapshot;

my $app = cli(own_home => 1);
my $d = testdist($app, "cpanfile_dist");
$app->run_in_dir($d, "install");
is $app->exit_code, 0 or diag $app->stderr;

my %dist = map { $_->name => $_ } Caravan::Test::Snapshot->load($app->dir->child("cpanfile_dist/cpanfile.snapshot"))->distributions;
is $dist{"Path-Class-0.26"} && $dist{"Path-Class-0.26"}->pathname, "K/KW/KWILLIAMS/Path-Class-0.26.tar.gz", "dist => with a version";
is $dist{"Hash-MultiValue-0.15"} && $dist{"Hash-MultiValue-0.15"}->pathname, "M/MI/MIYAGAWA/Hash-MultiValue-0.15.tar.gz", "dist => without one";
is $dist{"Cookie-Baker-0.08"} && $dist{"Cookie-Baker-0.08"}->pathname, "K/KA/KAZEBURO/Cookie-Baker-0.08.tar.gz", "dist => and mirror =>";
is $dist{"Try-Tiny-0.28"} && $dist{"Try-Tiny-0.28"}->pathname, "E/ET/ETHER/Try-Tiny-0.28.tar.gz", "url =>";

my $log = $app->build_log;
like $log, qr!^Fetching \Qhttp://cpan.metacpan.org/authors/id/K/KA/KAZEBURO/Cookie-Baker-0.08.tar.gz\E!m, "from the mirror given" or diag $log;
like $log, qr!^Fetching \Qhttp://backpan.perl.org/authors/id/E/ET/ETHER/Try-Tiny-0.28.tar.gz\E!m, "from the url given";

$app->run_in_dir($d, "exec", "perl", "-MPath::Class", "-MHash::MultiValue", "-MCookie::Baker", "-MTry::Tiny", "-e",
    'print join " ", $Path::Class::VERSION, $Hash::MultiValue::VERSION, $Cookie::Baker::VERSION, $Try::Tiny::VERSION');
is $app->stdout, "0.26 0.15 0.08 0.28", "each on \@INC" or diag $app->stderr;

# again: nothing to install (from cpm's 19_cpmfile.t)
$app->run_in_dir($d, "install");
is $app->exit_code, 0 or diag $app->stderr;
like $app->stderr, qr/^Up to date \(\d+ dists\)$/m, "a second install: up to date" or diag $app->stderr;

done_testing;
