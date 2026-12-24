# bead: the engine's threads stay within BEAD_MAX_THREADS whatever the number of targets.
# One OS thread per target and per dependency once made ~7,800 threads for 1,970 targets
# and panicked macOS's kernel. xt/bin/thread-guard kills the run past the cap.
use strict;
use Test::More;
use Bead::XT;
use Bead::XT::CLI 'carmel';
use FindBin;

plan skip_all => "bead only" unless Bead::XT::is_bead();

my $bead = Bead::XT::bead_bin();
my $guard = "$FindBin::Bin/../../bin/thread-guard";
my $app = cli();

# Plack's tree, every dist a target
my @mods = qw(
    Plack Apache::LogFormat::Compiler Cookie::Baker Devel::StackTrace Devel::StackTrace::AsHTML
    File::ShareDir Filesys::Notify::Simple HTTP::Entity::Parser HTTP::Headers::Fast HTTP::Message
    HTTP::MultiPartParser Hash::MultiValue Stream::Buffered Test::TCP Try::Tiny URI
    WWW::Form::UrlEncoded HTTP::Tiny Class::Inspector POSIX::strftime::Compiler
);

local $ENV{BEAD_MAX_THREADS} = 16;
# 16 engine threads, plus the helpers each running build has (its output's readers); without
# the budget this run reaches ~125
$app->cmd_ok($guard, 80, $bead, "cpm", "install", "-L", $app->dir->child('local')->stringify, @mods);
like $app->stderr, qr/thread-guard: peak (\d+) threads/;
my ($peak) = $app->stderr =~ /peak (\d+) threads/;
note "peak $peak threads";
ok -e $app->dir->child('local/lib/perl5/Plack.pm'), "installed";

done_testing;
