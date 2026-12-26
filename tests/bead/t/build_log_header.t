# bead cpanm: build.log starts with what the run used (cpanminus #495): the command line,
# the perl, the mirrors, tests, where modules go and the environment that changes them,
# with no credentials in it
use strict;
use Test::More;
use Bead::Test;

my $bead = Bead::Test::bead_bin();
my $home = Bead::Test::tempdir();
local $ENV{BEAD_HOME} = "$home/bead";
local $ENV{PERL_CPANM_HOME} = "$home/cpanm";
local $ENV{PERL_CPANM_OPT} = "--mirror-only";
local $ENV{BEAD_GITHUB_TOKEN} = "s3cret-github-token";
local $ENV{BEAD_COOLDOWN_EXEMPT} = "ghp_0123456789abcdefghijABCDEFGHIJ";
mkdir "$home/pan";

`$bead cpanm -n -L $home/l --mirror file://alice:hunter2\@localhost$home/pan Bead::Test::NotThere 2>&1`;
isnt $?, 0, "the module isn't on the mirror";
open my $fh, '<', "$home/cpanm/build.log" or die "build.log: $!";
my $log = do { local $/; <$fh> };

like $log, qr{^Command line: bead cpanm -n -L \S+/l --mirror file://localhost\S+/pan Bead::Test::NotThere$}m, "the command line";
like $log, qr{^Perl: \S*perl}m, "the perl";
like $log, qr{^Mirrors: file://localhost\S+/pan \(mirror only\)$}m, "the mirrors";
like $log, qr{^Tests: skipped \(--notest\)$}m, "tests";
like $log, qr{^Installing into: \S+/l \(self-contained\)$}m, "the lib";
like $log, qr{^  PERL_CPANM_OPT=--mirror-only$}m, "PERL_CPANM_OPT";
like $log, qr{^  BEAD_GITHUB_TOKEN \(value not shown\)$}m, "a token's name only";
like $log, qr{^  BEAD_COOLDOWN_EXEMPT \(value not shown\)$}m, "nor a value that looks like one";
my ($header) = $log =~ /\A(.*?^Environment:\n(?:  [^\n]*\n)*)/ms;
ok $header, "the header";
unlike $header, qr/hunter2|alice|s3cret|ghp_/, "no credentials in it" or diag $header;
unlike $log, qr/hunter2|s3cret|ghp_/, "nor in the rest of the log";

done_testing;
