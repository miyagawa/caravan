# caravan cpanm (caravan lib install): build.log starts with what the run used (cpanminus #495): the command line,
# the perl, the mirrors, tests, where modules go and the environment that changes them,
# with no credentials in it
use strict;
use Test::More;
use Caravan::Test;

my $caravan = Caravan::Test::caravan_bin();
my $home = Caravan::Test::tempdir();
local $ENV{CARAVAN_HOME} = "$home/caravan";
local $ENV{PERL_CPANM_HOME} = "$home/cpanm";
local $ENV{PERL_CPANM_OPT} = "--mirror-only";
local $ENV{CARAVAN_GITHUB_TOKEN} = "s3cret-github-token";
local $ENV{CARAVAN_COOLDOWN_EXEMPT} = "ghp_0123456789abcdefghijABCDEFGHIJ";
mkdir "$home/pan";

`$caravan cpanm -n -L $home/l --mirror file://alice:hunter2\@localhost$home/pan Caravan::Test::NotThere 2>&1`;
isnt $?, 0, "the module isn't on the mirror";
my $log = Caravan::Test::last_run_log("$home/caravan");

like $log, qr{^Command line: caravan cpanm -n -L \S+/l --mirror file://localhost\S+/pan Caravan::Test::NotThere$}m, "the command line";
like $log, qr{^Perl: \S*perl}m, "the perl";
like $log, qr{^Mirrors: file://localhost\S+/pan$}m, "the mirrors";
like $log, qr{^Tests: skipped \(--notest\)$}m, "tests";
like $log, qr{^Installing into: \S+/l, }m, "the lib";
like $log, qr{^  PERL_CPANM_OPT=--mirror-only$}m, "PERL_CPANM_OPT";
like $log, qr{^  CARAVAN_GITHUB_TOKEN \(value not shown\)$}m, "a token's name only";
like $log, qr{^  CARAVAN_COOLDOWN_EXEMPT \(value not shown\)$}m, "nor a value that looks like one";
my ($header) = $log =~ /\A(.*?^Environment:\n(?:  [^\n]*\n)*)/ms;
ok $header, "the header";
unlike $header, qr/hunter2|alice|s3cret|ghp_/, "no credentials in it" or diag $header;
unlike $log, qr/hunter2|s3cret|ghp_/, "nor in the rest of the log";

done_testing;
