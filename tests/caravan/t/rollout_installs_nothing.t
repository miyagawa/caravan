# caravan: a rollout whose ExtUtils::Install puts nothing in place (as when it reads a directory
# deleted under it, PER-187) fails, and local/ isn't marked as rolled out (PER-193): a later
# install would have kept the broken lib, and a program using local/ loaded whatever version the
# perl's site lib had.
#
# The fault is a hook in the rollout's perl: ExtUtils::Install::install, run from an
# artifact in the artifact repository, returns without installing anything.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

my $app = cli(clean => 1);
my $hook = $app->dir->child('hook');
$hook->mkpath;
$hook->child('InstallNothing.pm')->spew(<<'PERL');
package InstallNothing;
use strict;
use Cwd ();
use ExtUtils::Install ();
no warnings 'redefine';
my $install = \&ExtUtils::Install::install;
*ExtUtils::Install::install = sub {
    return 1 if Cwd::getcwd() =~ m{/builds/.+/Try-Tiny-0\.11\z};
    goto &$install;
};
1;
PERL

$app->write_cpanfile("requires 'Try::Tiny', '== 0.11';\n");
{
    local $ENV{PERL5OPT} = "-I$hook -MInstallNothing";
    $app->run("install", "--local");
}
isnt $app->exit_code, 0, "caravan install --local fails";
like $app->stderr, qr/Try-Tiny-0\.11/, "and names the artifact" or diag $app->stderr;
ok !$app->dir->child('local/.caravan-rollout')->exists, "local/ isn't marked as rolled out";

# without the fault, the next install rolls out again
$app->run("install", "--local");
is $app->exit_code, 0, "caravan install --local succeeds" or diag $app->stderr;
ok $app->dir->child('local/lib/perl5/Try/Tiny.pm')->exists, "local/ has Try::Tiny";
ok $app->dir->child('local/.caravan-rollout')->exists, "and is marked as rolled out";

done_testing;
