# caravan: an index's 02packages (--default-index URL) is asked for again on every run, as
# cpanm's --mirror-only does, so a module published a moment ago is found.
# CARAVAN_INDEX_MAX_AGE keeps the cached copy for that long without a request; a bad value is
# refused up front. An index that's down leaves the cached copy in use, with a warning that
# names it.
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


release($root, 'First', 'first');
my ($port, $pid) = serve($root, $log);
END { kill 'TERM', $pid if $pid }

my $app = cli(clean => 1);
my @install = ('lib', 'install', '-L', 'lib', '--default-index', "http://127.0.0.1:$port");
my $lib = $app->dir->child('lib');
$app->run_ok(@install, 'Caravan::Test::First');
is installed($lib)->{'Caravan-Test-First-1'}{pathname}, 'L/LO/LOCAL/Caravan-Test-First-1.tar.gz';

release($root, 'Second', 'second');
$app->run(@install, 'Caravan::Test::Second');
is $app->exit_code, 0, "a module published since the last run is found" or diag $app->stdout, $app->stderr;
is installed($lib)->{'Caravan-Test-Second-1'}{pathname}, 'L/LO/LOCAL/Caravan-Test-Second-1.tar.gz', "and installed";
ok module_file($lib, 'Caravan::Test::Second');
is scalar(grep m{02packages}, $log->lines), 2, "the mirror was asked for its index on both runs" or diag $log->slurp;

{
    local $ENV{CARAVAN_INDEX_MAX_AGE} = "1h";
    release($root, 'Third', 'third');
    $app->run(@install, '-n', 'Caravan::Test::Third');
    isnt $app->exit_code, 0, "CARAVAN_INDEX_MAX_AGE=1h: the copy checked a moment ago doesn't list a newer module";
    is scalar(grep m{02packages}, $log->lines), 2, "and the mirror wasn't asked" or diag $log->slurp;

    local $ENV{CARAVAN_INDEX_MAX_AGE} = "0";
    $app->run_ok(@install, '-n', 'Caravan::Test::Third');
    like $app->stdout, qr{LOCAL/Caravan-Test-Third-1\.tar\.gz}, "and it lists the release";
    is scalar(grep m{02packages}, $log->lines), 3, "CARAVAN_INDEX_MAX_AGE=0: asked again";

    local $ENV{CARAVAN_INDEX_MAX_AGE} = "soon";
    $app->run(@install, '-n', 'Caravan::Test::Third');
    isnt $app->exit_code, 0, "a bad CARAVAN_INDEX_MAX_AGE is an error";
    like $app->stderr, qr/CARAVAN_INDEX_MAX_AGE must be a time such as 1h/, "that says what it takes";
    is scalar(grep m{02packages}, $log->lines), 3, "before anything is asked";
}

# the mirror goes away: the copy answers, and caravan says it couldn't check
kill 'TERM', $pid;
waitpid $pid, 0;
$pid = 0;
{
    local $ENV{CARAVAN_RETRIES} = 0;
    $app->run(@install, '-n', 'Caravan::Test::Third');
    is $app->exit_code, 0, "the mirror is down: the cached index still answers" or diag $app->stderr;
    like $app->stdout, qr{LOCAL/Caravan-Test-Third-1\.tar\.gz}, "with the release it lists";
    like $app->stderr, qr{Couldn't check for a newer index \(http://127\.0\.0\.1:$port/modules/02packages\.details\.txt\.gz}, "and a warning names the index";
}

done_testing;
