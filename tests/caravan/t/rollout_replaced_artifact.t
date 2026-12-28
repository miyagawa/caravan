# caravan: a rollout reads each artifact from the shared artifact repository, and another
# process that builds the same dist at the same moment replaces it there (store::import
# swaps the new build in and deletes the old one). ExtUtils::Install reading a deleted
# directory installs nothing and doesn't fail, so local/ came out without the dist and
# `carton exec` saw whatever version the perl's site lib had. The rollout installs from
# the replacement instead.
#
# The other process is played by a chdir hook in the rollout's perl: right after the
# rollout enters the Try-Tiny-0.11 artifact, the hook puts a copy in its place and deletes
# the directory entered, once.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

my $app = cli(clean => 1);
my $hook = $app->dir->child('hook');
$hook->mkpath;
my $mark = $app->dir->child('swapped');
$hook->child('SwapOnce.pm')->spew(<<'PERL');
package SwapOnce;
use strict;
BEGIN {
    *CORE::GLOBAL::chdir = sub {
        my $dir = @_ ? $_[0] : $ENV{HOME};
        my $ok = CORE::chdir($dir);
        if ($ok && defined $dir && $dir =~ m{/builds/.+/Try-Tiny-0\.11\z} && !-e $ENV{SWAP_ONCE_MARK}) {
            open my $fh, '>', $ENV{SWAP_ONCE_MARK} or die "$ENV{SWAP_ONCE_MARK}: $!";
            close $fh;
            system('cp', '-Rp', $dir, "$dir.new") == 0 or die "cp $dir: $?";
            rename $dir, "$dir.gone" or die "rename $dir: $!";
            rename "$dir.new", $dir or die "rename $dir.new: $!";
            system('rm', '-rf', "$dir.gone") == 0 or die "rm $dir.gone: $?";
        }
        $ok;
    };
}
1;
PERL

$app->write_cpanfile("requires 'Try::Tiny', '== 0.11';\n");
{
    local $ENV{PERL5OPT} = "-I$hook -MSwapOnce";
    local $ENV{SWAP_ONCE_MARK} = "$mark";
    $app->run("install", "--local");
}
is $app->exit_code, 0, "caravan install --local succeeded" or diag $app->stderr;
ok $mark->exists, "the artifact was replaced during the rollout";
ok $app->dir->child('local/lib/perl5/Try/Tiny.pm')->exists, "local/ has Try::Tiny all the same";

# caravan exec loads from the artifact repository: perl itself reads local/
$app->cmd($^X, "-Ilocal/lib/perl5", "-e", "use Try::Tiny 1");
like $app->stderr, qr/Try::Tiny .* 0\.11/, "perl -Ilocal/lib/perl5 loads the 0.11 in local/";
$app->cmd($^X, "-Ilocal/lib/perl5", "-MTry::Tiny", "-e", 'print "$Try::Tiny::VERSION $INC{q{Try/Tiny.pm}}\n"');
is $app->stdout, "0.11 local/lib/perl5/Try/Tiny.pm\n", "from local/, not the perl's site lib" or diag $app->stderr;

done_testing;
