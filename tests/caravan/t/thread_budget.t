# caravan: the engine's thread count doesn't grow with the number of targets: installs are
# tasks on a fixed pool of workers. One OS thread per target and per dependency once made
# ~7,800 threads for 1,970 targets and panicked macOS's kernel. tests/bin/thread-guard
# kills the run past the cap.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use FindBin;


my $caravan = Caravan::Test::caravan_bin();
my $guard = "$FindBin::Bin/../../bin/thread-guard";
my $app = cli();

# Plack's tree, every dist a target
my @mods = qw(
    Plack Apache::LogFormat::Compiler Cookie::Baker Devel::StackTrace Devel::StackTrace::AsHTML
    File::ShareDir Filesys::Notify::Simple HTTP::Entity::Parser HTTP::Headers::Fast HTTP::Message
    HTTP::MultiPartParser Hash::MultiValue Stream::Buffered Test::TCP Try::Tiny URI
    WWW::Form::UrlEncoded HTTP::Tiny Class::Inspector POSIX::strftime::Compiler
);

# the workers (two per build slot and 16 more), the lookahead's 8, and the helpers each
# running build has (its output's readers); a thread per target and dependency reached ~125
$app->cmd_ok($guard, 80, $caravan, "cpm", "install", "-L", $app->dir->child('local')->stringify, @mods);
like $app->stderr, qr/thread-guard: peak (\d+) threads/;
my ($peak) = $app->stderr =~ /peak (\d+) threads/;
note "peak $peak threads";
ok -e $app->dir->child('local/lib/perl5/Plack.pm'), "installed";

done_testing;
