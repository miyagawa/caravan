# bead cpanm: an archive is fetched once: a path on a mirror names one archive for good,
# as on CPAN, so the download cache's copy is used again, --reinstall included. A mirror
# that published another archive under the same path is asked again once the cached copy
# is removed from $BEAD_CACHE_DIR/dists, the way the README and DESIGN.md give.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI q(carmel);
use Archive::Tar;
use IO::Compress::Gzip qw(gzip $GzipError);
use IO::Socket::INET;
use Path::Tiny ();

my $bead = Bead::Test::bead_bin();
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

# Bead-Test-NAME-1.tar.gz on the DarkPAN, its module saying $marker; then its 02packages
my %listed;
sub release {
    my($root, $name, $marker) = @_;
    my $tar = Archive::Tar->new;
    $tar->add_data("Bead-Test-$name-1/Makefile.PL", qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Bead::Test::$name", VERSION => "1");\n});
    $tar->add_data("Bead-Test-$name-1/lib/Bead/Test/$name.pm", qq{package Bead::Test::$name;\nour \$VERSION = "1";\nsub marker { "$marker" }\n1;\n});
    my $file = $root->child("authors/id/L/LO/LOCAL/Bead-Test-$name-1.tar.gz");
    $file->parent->mkpath;
    $tar->write("$file", COMPRESS_GZIP) or die $tar->error;
    $listed{$name} = 1;
    my $text = "File: 02packages.details.txt\nLine-Count: " . (keys %listed) . "\n\n" . join "", map sprintf("%-40s %s  %s\n", "Bead::Test::$_", 1, "L/LO/LOCAL/Bead-Test-$_-1.tar.gz"), sort keys %listed;
    $root->child("modules")->mkpath;
    gzip \$text => $root->child("modules/02packages.details.txt.gz")->stringify or die $GzipError;
}


release($root, 'Again', 'before');
my ($port, $pid) = serve($root, $log);
END { kill 'TERM', $pid if $pid }

my $app = cli(clean => 1);
my @cpanm = ($bead, 'cpanm', '--mirror', "http://127.0.0.1:$port", '--mirror-only');
my $marker = sub { $app->dir->child("$_[0]/lib/perl5/Bead/Test/Again.pm")->slurp =~ /marker \{ "(\w+)"/ ? $1 : '' };
$app->cmd_ok(@cpanm, '-L', 'one', 'Bead::Test::Again');
is $marker->('one'), 'before';

release($root, 'Again', 'after');
my %env = $app->_env;
my $dists = Path::Tiny::path($env{BEAD_CACHE_DIR})->child('dists');
my @cached;
$dists->visit(sub { push @cached, $_[0] if $_[0]->basename eq 'Bead-Test-Again-1.tar.gz' }, { recurse => 1 });
is scalar(@cached), 1, "the archive is in $dists, under its mirror and PAUSE path" or diag explain [ map "$_", @cached ];
like "$cached[0]", qr{/L/LO/LOCAL/Bead-Test-Again-1\.tar\.gz$};

$app->cmd_ok(@cpanm, '-L', 'two', 'Bead::Test::Again');
is $marker->('two'), 'before', "the cached archive is installed, not the one published since";

$dists->remove_tree;
$app->cmd_ok(@cpanm, '-L', 'three', 'Bead::Test::Again');
is $marker->('three'), 'after', "with the cache's dists removed, the mirror's archive is fetched";
$app->cmd_ok(@cpanm, '-L', 'one', '--reinstall', 'Bead::Test::Again');
is $marker->('one'), 'after', "and --reinstall installs it";

done_testing;
