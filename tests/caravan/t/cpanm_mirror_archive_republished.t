# caravan: an archive is fetched once: a path on an index (--default-index URL) names one
# archive for good, as on CPAN, so the download cache's copy is used again, --reinstall
# included. An index that published another archive under the same path is asked again
# once the cached copy is removed from $CARAVAN_CACHE_DIR/dists and the dist is rebuilt with
# caravan lib install --reinstall (its build is reused until then), as the README and
# DESIGN.md give; a project's cpanfile.snapshot.sha256 then names the changed archive.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;
use Archive::Tar;
use IO::Compress::Gzip qw(gzip $GzipError);
use IO::Socket::INET;
use Path::Tiny ();

my $root = Path::Tiny->tempdir;
my $log = Path::Tiny->tempfile;

# a DarkPAN over http: its files by path, each request logged as "PORT PATH AUTH"
sub serve {
    my($root, $log, $redirect_to) = @_;
    my $server = IO::Socket::INET->new(LocalAddr => "127.0.0.1", LocalPort => 0, Listen => 5, ReuseAddr => 1) or die $!;
    my $port = $server->sockport;
    my $pid = fork // die $!;
    if (!$pid) {
        while (my $c = $server->accept) {
            my $req = <$c> // next;
            my $auth = "-";
            while (my $l = <$c>) {
                last if $l =~ /^\r?\n$/;
                $auth = $1 if $l =~ /^Authorization: (.+?)\r?$/i;
            }
            my ($path) = $req =~ m{^\w+ (\S+)};
            $log->append("$port $path $auth\n");
            my $f = $root->child($path);
            if ($redirect_to && $path =~ /\.tar\.gz$/) {
                print $c "HTTP/1.0 302 Found\r\nLocation: http://127.0.0.1:$redirect_to$path\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            } elsif (-f $f) {
                my $body = $f->slurp_raw;
                print $c "HTTP/1.0 200 OK\r\nContent-Length: " . length($body) . "\r\nConnection: close\r\n\r\n$body";
            } else {
                print $c "HTTP/1.0 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            }
            close $c;
        }
        exit 0;
    }
    ($port, $pid);
}

# Caravan-Test-NAME-1.tar.gz on the DarkPAN, its module saying $marker; then its 02packages
my %listed;
sub release {
    my($root, $name, $marker) = @_;
    my $tar = Archive::Tar->new;
    $tar->add_data("Caravan-Test-$name-1/Makefile.PL", qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Caravan::Test::$name", VERSION => "1");\n});
    $tar->add_data("Caravan-Test-$name-1/lib/Caravan/Test/$name.pm", qq{package Caravan::Test::$name;\nour \$VERSION = "1";\nsub marker { "$marker" }\n1;\n});
    my $file = $root->child("authors/id/L/LO/LOCAL/Caravan-Test-$name-1.tar.gz");
    $file->parent->mkpath;
    $tar->write("$file", COMPRESS_GZIP) or die $tar->error;
    $listed{$name} = 1;
    my $text = "File: 02packages.details.txt\nLine-Count: " . (keys %listed) . "\n\n" . join "", map sprintf("%-40s %s  %s\n", "Caravan::Test::$_", 1, "L/LO/LOCAL/Caravan-Test-$_-1.tar.gz"), sort keys %listed;
    $root->child("modules")->mkpath;
    gzip \$text => $root->child("modules/02packages.details.txt.gz")->stringify or die $GzipError;
}


release($root, 'Again', 'before');
my ($port, $pid) = serve($root, $log);
END { kill 'TERM', $pid if $pid }

my $app = cli(clean => 1);
my @install = ('lib', 'install', '--default-index', "http://127.0.0.1:$port");
my $marker = sub { $app->dir->child("$_[0]/lib/perl5/Caravan/Test/Again.pm")->slurp =~ /marker \{ "(\w+)"/ ? $1 : '' };
$app->run_ok(@install, '-L', 'one', 'Caravan::Test::Again');
is $marker->('one'), 'before';
is installed($app->dir->child('one'))->{'Caravan-Test-Again-1'}{pathname}, 'L/LO/LOCAL/Caravan-Test-Again-1.tar.gz';
is scalar(grep m{ /authors/id/L/LO/LOCAL/Caravan-Test-Again-1\.tar\.gz }, $log->lines), 1, "fetched from the index";

release($root, 'Again', 'after');
my %env = $app->_env;
my $dists = Path::Tiny::path($env{CARAVAN_CACHE_DIR})->child('dists');
my @cached;
$dists->visit(sub { push @cached, $_[0] if $_[0]->basename eq 'Caravan-Test-Again-1.tar.gz' }, { recurse => 1 });
is scalar(@cached), 1, "the archive is in $dists, under its mirror and PAUSE path" or diag explain [ map "$_", @cached ];
like "$cached[0]", qr{/L/LO/LOCAL/Caravan-Test-Again-1\.tar\.gz$};

$app->run_ok(@install, '-L', 'two', 'Caravan::Test::Again');
is $marker->('two'), 'before', "the cached archive is installed, not the one published since";
is scalar(grep m{ /authors/id/L/LO/LOCAL/Caravan-Test-Again-1\.tar\.gz }, $log->lines), 1, "and the index wasn't asked for it";
$app->run_ok(@install, '-L', 'two', '--reinstall', 'Caravan::Test::Again');
is $marker->('two'), 'before', "--reinstall builds it again from the cached archive";
is scalar(grep m{ /authors/id/L/LO/LOCAL/Caravan-Test-Again-1\.tar\.gz }, $log->lines), 1, "still without asking the index";

$dists->remove_tree;
$app->run_ok(@install, "-L", "three", "Caravan::Test::Again");
is $marker->('three'), 'before', "with the cache's dists removed, the build made from the first archive is still used";
is scalar(grep m{ /authors/id/L/LO/LOCAL/Caravan-Test-Again-1\.tar\.gz }, $log->lines), 1, "and the index isn't asked";
$app->run_ok(@install, '-L', 'one', '--reinstall', 'Caravan::Test::Again');
is $marker->('one'), 'after', "--reinstall builds it again, from the index's archive";
is scalar(grep m{ /authors/id/L/LO/LOCAL/Caravan-Test-Again-1\.tar\.gz }, $log->lines), 2, "fetched once since the cached copy was removed";

# a project: its install uses the build too, until that's removed (`caravan info --path` names it)
release($root, 'Proj', 'before');
my $proj = cli(clean => 1);
$proj->write_cpanfile("mirror 'http://127.0.0.1:$port';\nrequires 'Caravan::Test::Proj';\n");
$proj->run_ok("install");
my $proj_marker = sub { $proj->run_ok("exec", "perl", "-MCaravan::Test::Proj", "-e", "print Caravan::Test::Proj::marker()"); $proj->stdout };
my $proj_fetches = sub { scalar grep m{ /authors/id/L/LO/LOCAL/Caravan-Test-Proj-1\.tar\.gz }, $log->lines };
is $proj_marker->(), 'before', "a project";
release($root, 'Proj', 'after');
my %proj_env = $proj->_env;
Path::Tiny::path($proj_env{CARAVAN_CACHE_DIR})->child('dists')->remove_tree;
$proj->run_ok("install");
is $proj_marker->(), 'before', "the project's install uses the build made from the first archive";
is $proj_fetches->(), 1, "and doesn't ask the index";
# rebuilt with caravan lib install --reinstall (the same index): the project's builds are
# that build, and the checksum the project recorded for the old archive names the change
$proj->run_ok("lib", "install", "--default-index", "http://127.0.0.1:$port", "-L", "rebuild", "--reinstall", "Caravan::Test::Proj");
is $proj_fetches->(), 2, "--reinstall fetches the index's archive";
$proj->run_fails("install");
like $proj->stderr, qr/the artifact Caravan-Test-Proj-1 was built from an archive with sha256 \w+, but \S+cpanfile\.snapshot\.sha256 says/, "the project's checksum catches the republished archive";
# accepted: its line in cpanfile.snapshot.sha256 removed
my $sums = $proj->dir->child("cpanfile.snapshot.sha256");
$sums->spew(grep !m{ L/LO/LOCAL/Caravan-Test-Proj-1\.tar\.gz$}, $sums->lines);
$proj->run_ok("install");
is $proj_marker->(), 'after', "with its line removed, the project uses the new build";
like $sums->slurp, qr{^\w{64}  L/LO/LOCAL/Caravan-Test-Proj-1\.tar\.gz$}m, "and records the new archive's checksum";

done_testing;
