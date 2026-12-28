# caravan: `caravan package` with an archive the download cache doesn't have (a cleaned cache,
# one from before each mirror had its own namespace) downloads it from the dist's mirror
# into that mirror's namespace, checked against the lock's hash; `--cached` downloads
# nothing and says to run without it. The mirror is served over http, as a file: mirror's
# archives aren't cached.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Archive::Tar;
use Digest::SHA;
use IO::Compress::Gzip qw(gzip $GzipError);
use IO::Socket::INET;
use Path::Tiny ();

my $app = cli(clean => 1);
my $state = $app->dir->child('.state');   # CARAVAN_CACHE_DIR is .state/cache
my $files = Path::Tiny->tempdir;          # what the server serves, by file name

my $tar = Archive::Tar->new;
$tar->add_data("Caravan-Test-Ns-1/Makefile.PL", qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Caravan::Test::Ns", VERSION => "1");\n});
$tar->add_data("Caravan-Test-Ns-1/lib/Caravan/Test/Ns.pm", qq{package Caravan::Test::Ns;\nour \$VERSION = "1";\n1;\n});
$tar->write($files->child("Caravan-Test-Ns-1.tar.gz")->stringify, COMPRESS_GZIP) or die $tar->error;
my $text = "File: 02packages.details.txt\nLine-Count: 1\n\n" . sprintf("%-40s %s  %s\n", 'Caravan::Test::Ns', 1, 'L/LO/LOCAL/Caravan-Test-Ns-1.tar.gz');
gzip \$text => $files->child('02packages.details.txt.gz')->stringify or die $GzipError;
my $real = Digest::SHA->new(256)->addfile($files->child("Caravan-Test-Ns-1.tar.gz")->stringify, 'b')->hexdigest;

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

$app->write_cpanfile("mirror 'http://127.0.0.1:$port/teamA/';\nrequires 'Caravan::Test::Ns';\n");
$app->run_ok("install");
my $dists = $state->child('cache/dists');
my $cached = sub { grep { $_->basename eq 'Caravan-Test-Ns-1.tar.gz' } @{ $dists->visit(sub { push @{$_[1]{f}}, $_[0] }, { recurse => 1 })->{f} || [] } };
my @before = $cached->();
is scalar(@before), 1, "cached by the install";
$dists->remove_tree({ safe => 0 });

$app->run("package", "--cached");
isnt $app->exit_code, 0, "--cached with nothing cached fails";
like $app->stderr, qr/L\/LO\/LOCAL\/Caravan-Test-Ns-1\.tar\.gz not found in .*run without it/, "and says to run without --cached";
ok !$cached->(), "downloading nothing";

$app->run_ok("package");
my $vendored = $app->dir->child('vendor/cache/authors/id/L/LO/LOCAL/Caravan-Test-Ns-1.tar.gz');
is(Digest::SHA->new(256)->addfile($vendored->stringify, "b")->hexdigest, $real, "caravan package fetched the archive");
is_deeply [ map "$_", $cached->() ], [ map "$_", @before ], "into the mirror's namespace";

# the mirror now serves other bytes at that path: the lock's hash refuses them
$files->child("Caravan-Test-Ns-1.tar.gz")->spew_raw("not the archive that was locked\n");
$dists->remove_tree({ safe => 0 });
$app->run("package");
isnt $app->exit_code, 0, "an archive that doesn't match the lock fails";
like $app->stderr, qr/Caravan-Test-Ns-1\.tar\.gz has sha256 \w+, but \S+cpanfile\.snapshot\.sha256 says \Q$real\E/, "naming both hashes";
ok !$cached->(), "and isn't cached";

done_testing;
