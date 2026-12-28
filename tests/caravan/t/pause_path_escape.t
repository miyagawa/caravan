# caravan: a path in a mirror's 02packages that isn't a PAUSE path (`../../../evil/...`, an
# absolute path) names no file outside the download cache: its line is skipped with a
# warning, nothing is written outside CARAVAN_CACHE_DIR, and a file already at that place isn't
# taken for a cached archive, or deleted as a bad one (PER-200). The mirror is served over
# http, as a file: mirror's archives aren't cached.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Archive::Tar;
use IO::Compress::Gzip qw(gzip $GzipError);
use IO::Socket::INET;
use Path::Tiny ();

my $app = cli(clean => 1);
my $state = $app->dir->child('.state');   # CARAVAN_CACHE_DIR is .state/cache
my $files = Path::Tiny->tempdir;          # what the server serves, by file name

my $release = sub {
    my($name) = @_;
    (my $pkg = $name) =~ s/-/::/g;
    my $tar = Archive::Tar->new;
    $tar->add_data("$name-1/Makefile.PL", qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "$pkg", VERSION => "1");\n});
    (my $pm = "lib/$pkg.pm") =~ s{::}{/}g;
    $tar->add_data("$name-1/$pm", qq{package $pkg;\nour \$VERSION = "1";\n1;\n});
    $tar->write($files->child("$name-1.tar.gz")->stringify, COMPRESS_GZIP) or die $tar->error;
};
$release->($_) for qw(Caravan-Test-Fine Caravan-Test-Escape Caravan-Test-Abs);

my $abs = $state->child('abs/Caravan-Test-Abs-1.tar.gz');
my $rows = join "", map { sprintf "%-40s %s  %s\n", @$_ } (
    [ 'Caravan::Test::Fine',   1, 'L/LO/LOCAL/Caravan-Test-Fine-1.tar.gz' ],
    [ 'Caravan::Test::Escape', 1, '../../../evil/Caravan-Test-Escape-1.tar.gz' ],
    [ 'Caravan::Test::Victim', 1, '../../../victim/Caravan-Test-Victim-1.tar.gz' ],
    [ 'Caravan::Test::Abs',    1, "$abs" ],
);
my $text = "File: 02packages.details.txt\nLine-Count: 4\n\n$rows";
gzip \$text => $files->child('02packages.details.txt.gz')->stringify or die $GzipError;

# a static http server: any path is answered with the file of its last component's name
my $server = IO::Socket::INET->new(LocalAddr => '127.0.0.1', LocalPort => 0, Listen => 5, ReuseAddr => 1) or die $!;
my $port = $server->sockport;
my $pid = fork // die $!;
if (!$pid) {
    while (my $c = $server->accept) {
        my $req = <$c> // next;
        while (my $l = <$c>) { last if $l =~ /^\r?\n$/ }
        my ($path) = $req =~ m{^\w+ (\S+)};
        (my $name = $path) =~ s{.*/}{};
        my $f = $files->child($name);
        if ($name ne '' && -f $f) {
            my $body = $f->slurp_raw;
            print $c "HTTP/1.0 200 OK\r\nContent-Length: " . length($body) . "\r\nConnection: close\r\n\r\n$body";
        } else {
            print $c "HTTP/1.0 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        }
        close $c;
    }
    exit 0;
}
END { kill 'TERM', $pid if $pid }

# a user's file where Victim's line points: it isn't an archive
my $victim = $state->child('victim/Caravan-Test-Victim-1.tar.gz');
$victim->parent->mkpath;
$victim->spew("my notes\n");

my $install = sub {
    my($module) = @_;
    $app->write_cpanfile("mirror 'http://127.0.0.1:$port/';\nrequires '$module';\n");
    $app->run("install");
};

$install->('Caravan::Test::Fine');
is $app->exit_code, 0, "a good line of the index installs" or diag $app->stderr;
ok -s $state->child('cache/dists')->visit(sub { $_[1]->{f} = $_[0] if $_[0]->basename eq 'Caravan-Test-Fine-1.tar.gz' }, { recurse => 1 })->{f}, "and is cached";

for my $module (qw(Caravan::Test::Escape Caravan::Test::Victim Caravan::Test::Abs)) {
    $install->($module);
    isnt $app->exit_code, 0, "$module isn't installed";
    like $app->stderr, qr/line for $module: Invalid PAUSE path/, "its line is an error, naming it" or diag $app->stderr;
}

# a cpanfile's dist, and a snapshot's pathname, that isn't one is an error naming it
$app->write_cpanfile("mirror 'http://127.0.0.1:$port/';\nrequires 'Caravan::Test::Escape', dist => 'LOCAL/../../../../evil/Caravan-Test-Escape-1.tar.gz';\n");
$app->run("install");
isnt $app->exit_code, 0, "a bad dist => fails";
like $app->stderr, qr{Invalid PAUSE path "LOCAL/\.\./\.\./\.\./\.\./evil/Caravan-Test-Escape-1\.tar\.gz"}, "naming it" or diag $app->stderr;

$app->write_cpanfile("mirror 'http://127.0.0.1:$port/';\nrequires 'Caravan::Test::Fine';\n");
$app->write_file('cpanfile.snapshot', <<'SNAP');
# carton snapshot format: version 1.0
DISTRIBUTIONS
  Caravan-Test-Fine-1
    pathname: L/LO/LOCAL/../../../../../evil/Caravan-Test-Fine-1.tar.gz
    provides:
      Caravan::Test::Fine 1
    requirements:
      ExtUtils::MakeMaker 0
SNAP
$app->run("install");
isnt $app->exit_code, 0, "a bad snapshot pathname fails";
like $app->stderr, qr{Caravan-Test-Fine-1's pathname: Invalid PAUSE path "L/LO/LOCAL/\.\./}, "naming it" or diag $app->stderr;
$app->dir->child('cpanfile.snapshot')->remove;

ok !-e $state->child('evil'), "nothing is written outside the cache" or diag `find $state/evil`;
ok !-e $abs, "nor at an absolute path";
is eval { $victim->slurp }, "my notes\n", "the user's file at a bad path is neither read nor deleted";

done_testing;
